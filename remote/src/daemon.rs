//! The computer's side: lets linked phones make a closed list of requests to the terminal host.
use crate::{
    CODE_SECONDS, LINK, MAX_ANSWER, MAX_REQUEST, NOT_LINKED, PAIR, SECRET, clean_name, encode_code,
    store::{MAX_PHONES, Phone, State, Store, me, now},
    unhex,
};
use anyhow::{Context, Result, ensure};
use base64::Engine;
use iroh::{
    Endpoint, EndpointId, RelayMode, SecretKey,
    endpoint::{Connection, Incoming, QuicTransportConfig, presets},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{Notify, Semaphore, oneshot},
    time::timeout,
};

const MAX_FAILURES: u32 = 5;
const HANDSHAKES: usize = 32;
const STREAMS: u32 = 16;
/// A phone that stops reading a terminal gives its size back after this.
const SIZE_LEASE: Duration = Duration::from_secs(15);
const TICK: Duration = Duration::from_secs(5);

/// Everything a linked phone can ask the host. Stopping the host, opening agents, credentials and
/// settings are not here on purpose.
pub fn allowed(op: &str) -> bool {
    matches!(op, "term_list" | "term_read" | "term_write" | "term_resize" | "term_screen" | "native_activity")
}

struct Waiting {
    id: EndpointId,
    name: String,
    answer: oneshot::Sender<bool>,
}

struct Code {
    secret: [u8; SECRET],
    expires: Instant,
    failures: u32,
    waiting: Option<Waiting>,
}

/// A terminal a phone resized: what to give back, and to whom it belongs meanwhile.
struct Lease {
    before: Value,
    phone: Value,
    conn: usize,
    seen: Instant,
}

pub struct Daemon {
    pub endpoint: Endpoint,
    store: Store,
    host: PathBuf,
    state: Mutex<State>,
    code: Mutex<Option<Code>>,
    links: Mutex<Vec<(EndpointId, Connection)>>,
    leases: Mutex<HashMap<String, Lease>>,
    handshakes: Arc<Semaphore>,
    stop: Notify,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn error(code: &str) -> Value {
    json!({"err": {"code": code}})
}

fn same(a: &[u8; SECRET], b: &[u8; SECRET]) -> bool {
    std::hint::black_box(a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y))) == 0
}

pub async fn bind(key: SecretKey, relay: Option<&str>) -> Result<Endpoint> {
    let transport = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(STREAMS.into())
        .max_concurrent_uni_streams(0u32.into())
        .build();
    let mut builder = Endpoint::builder(presets::N0)
        .secret_key(key)
        .alpns(vec![LINK.to_vec(), PAIR.to_vec()])
        .transport_config(transport);
    if let Some(url) = relay {
        builder = builder.relay_mode(RelayMode::custom([url.parse()?]));
    }
    Ok(builder.bind().await?)
}

impl Daemon {
    pub fn new(endpoint: Endpoint, store: Store, host: PathBuf) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            state: Mutex::new(store.state()?),
            endpoint, store, host,
            code: Mutex::default(),
            links: Mutex::default(),
            leases: Mutex::default(),
            handshakes: Arc::new(Semaphore::new(HANDSHAKES)),
            stop: Notify::new(),
        }))
    }

    /// Accepts phones until access is turned off or there is nobody left to wait for.
    pub async fn run(self: &Arc<Self>, control: UnixListener) {
        let mut tick = tokio::time::interval(TICK);
        let mut idle = 0;
        loop {
            tokio::select! {
                () = self.stop.notified() => break,
                incoming = self.endpoint.accept() => {
                    let Some(incoming) = incoming else { break };
                    let Ok(permit) = self.handshakes.clone().try_acquire_owned() else {
                        incoming.refuse();
                        continue;
                    };
                    let daemon = self.clone();
                    tokio::spawn(async move { daemon.incoming(incoming, permit).await; });
                }
                stream = control.accept() => {
                    if let Ok((stream, _)) = stream {
                        let daemon = self.clone();
                        tokio::spawn(async move { daemon.local(stream).await; });
                    }
                }
                _ = tick.tick() => {
                    self.expire().await;
                    let needed = !lock(&self.state).phones.is_empty() || lock(&self.code).is_some();
                    idle = if needed { 0 } else { idle + 1 };
                    if idle > 3 { break; }
                }
            }
        }
        self.disconnect(None);
        self.give_back(|_| true).await;
        self.endpoint.close().await;
    }

    async fn incoming(self: Arc<Self>, incoming: Incoming, permit: tokio::sync::OwnedSemaphorePermit) {
        let Ok(Ok(c)) = timeout(Duration::from_secs(10), incoming).await else { return };
        match c.alpn() {
            PAIR => {
                self.pairing(&c).await;
                // Leave the phone time to read the answer; it is the one that closes.
                let _ = timeout(Duration::from_secs(5), c.closed()).await;
                c.close(0u32.into(), b"done");
            }
            LINK => {
                let id = c.remote_id();
                // Checked and registered under the same lock: removing a phone cannot miss it.
                let name = {
                    let state = lock(&self.state);
                    let name = state.phones.iter().find(|p| p.id == id).filter(|_| state.enabled).map(|p| p.name.clone());
                    if name.is_some() {
                        lock(&self.links).push((id, c.clone()));
                    }
                    name
                };
                drop(permit);
                let Some(name) = name else {
                    c.close(NOT_LINKED.into(), b"not linked");
                    return;
                };
                self.store.log(&name, "conectado");
                self.serve(&c).await;
                let conn = c.stable_id();
                lock(&self.links).retain(|(_, other)| other.stable_id() != conn);
                self.give_back(|lease| lease.conn == conn).await;
                self.seen(id);
                self.store.log(&name, "desconectado");
            }
            _ => c.close(0u32.into(), b"protocol"),
        }
    }

    fn seen(&self, id: EndpointId) {
        let mut state = lock(&self.state);
        if let Some(phone) = state.phones.iter_mut().find(|p| p.id == id) {
            phone.seen_at = now();
            let _ = self.store.save(&state);
        }
    }

    async fn serve(self: &Arc<Self>, c: &Connection) {
        while let Ok((mut send, mut recv)) = c.accept_bi().await {
            let (daemon, c) = (self.clone(), c.clone());
            tokio::spawn(async move {
                let answer = match timeout(Duration::from_secs(20), recv.read_to_end(MAX_REQUEST)).await {
                    Ok(Ok(body)) => daemon.request(&c, &body).await,
                    _ => error("bad_request"),
                };
                let _ = send.write_all(answer.to_string().as_bytes()).await;
                let _ = send.finish();
            });
        }
    }

    async fn request(&self, c: &Connection, body: &[u8]) -> Value {
        // The connection of a removed phone is closed; a request already read stops here.
        if !lock(&self.state).phones.iter().any(|p| p.id == c.remote_id()) {
            return error("not_linked");
        }
        let Ok(Value::Object(mut request)) = serde_json::from_slice(body) else { return error("bad_request") };
        let params = request.remove("params").unwrap_or_else(|| json!({}));
        let Some(op) = request.get("op").and_then(Value::as_str) else { return error("bad_request") };
        let terminal = params["terminal_id"].as_str().unwrap_or_default().to_owned();
        match op {
            "hello" => json!({"ok": {"name": computer()}}),
            "leave" => {
                let conn = c.stable_id();
                self.release(|id, lease| id == terminal && lease.conn == conn).await;
                json!({"ok": null})
            }
            op if !allowed(op) => error("not_allowed"),
            "term_resize" => self.resize(c.stable_id(), &terminal, params).await,
            op => {
                if op == "term_read" && let Some(lease) = lock(&self.leases).get_mut(&terminal)
                    && lease.conn == c.stable_id() {
                    lease.seen = Instant::now();
                }
                let mut answer = self.host(op, params).await;
                // A JSON list of numbers takes almost three times the mobile data.
                if op == "term_read" && let Some(data) = answer["ok"].get_mut("data") {
                    let bytes: Vec<u8> = data.as_array().into_iter().flatten().filter_map(|n| n.as_u64()?.try_into().ok()).collect();
                    *data = json!(base64::engine::general_purpose::STANDARD.encode(bytes));
                }
                answer
            }
        }
    }

    async fn size(&self, terminal: &str) -> Option<Value> {
        self.host("term_status", json!({"terminal_id": terminal})).await["ok"].get("size").cloned()
    }

    async fn resize(&self, conn: usize, terminal: &str, params: Value) -> Value {
        let Some(current) = self.size(terminal).await else { return error("unknown_terminal") };
        let answer = self.host("term_resize", params).await;
        if let Some(size) = answer["ok"].get("size") {
            let mut leases = lock(&self.leases);
            // Another phone's size is not the computer's: what is given back stays the same.
            let before = leases.get(terminal).filter(|l| l.phone == current).map_or(current, |l| l.before.clone());
            leases.insert(terminal.to_owned(), Lease { before, phone: size.clone(), conn, seen: Instant::now() });
        }
        answer
    }

    async fn give_back(&self, which: impl Fn(&Lease) -> bool) {
        self.release(|_, lease| which(lease)).await;
    }

    async fn release(&self, which: impl Fn(&str, &Lease) -> bool) {
        let ended: Vec<(String, Lease)> = lock(&self.leases).extract_if(|id, lease| which(id, lease)).collect();
        for (id, lease) in ended {
            // The computer may have taken its size back already: then there is nothing to undo.
            if self.size(&id).await.as_ref() == Some(&lease.phone) {
                self.host("term_resize", json!({"terminal_id": id, "size": lease.before})).await;
            }
        }
    }

    async fn expire(&self) {
        {
            let mut code = lock(&self.code);
            if code.as_ref().is_some_and(|c| c.expires <= Instant::now()) {
                *code = None;
            }
        }
        self.give_back(|lease| lease.seen.elapsed() > SIZE_LEASE).await;
    }

    /// One frame each way, as the window does. The host must be this user's.
    async fn host(&self, op: &str, params: Value) -> Value {
        let call = async {
            let mut s = UnixStream::connect(&self.host).await.map_err(|_| "host_unavailable")?;
            if s.peer_cred().map(|c| c.uid()).ok() != Some(me()) {
                return Err("host_unavailable");
            }
            let body = json!({"op": op, "params": params}).to_string();
            let mut frame = (body.len() as u32).to_be_bytes().to_vec();
            frame.extend_from_slice(body.as_bytes());
            s.write_all(&frame).await.map_err(|_| "host_unavailable")?;
            let mut answer = Vec::new();
            let length = s.read_u32().await.map_err(|_| "outcome_unknown")? as usize;
            if length > MAX_ANSWER {
                return Err("outcome_unknown");
            }
            answer.resize(length, 0);
            s.read_exact(&mut answer).await.map_err(|_| "outcome_unknown")?;
            serde_json::from_slice(&answer).map_err(|_| "outcome_unknown")
        };
        match timeout(Duration::from_secs(12), call).await {
            Ok(Ok(value)) => value,
            Ok(Err(code)) => error(code),
            Err(_) => error("outcome_unknown"),
        }
    }

    async fn pairing(&self, c: &Connection) {
        let Ok(Ok((mut send, mut recv))) = timeout(Duration::from_secs(10), c.accept_bi()).await else { return };
        let Ok(Ok(body)) = timeout(Duration::from_secs(10), recv.read_to_end(1024)).await else { return };
        let request: Value = serde_json::from_slice(&body).unwrap_or_default();
        let answer = match self.wait_for_owner(c, &request).await {
            Ok(()) => json!({"ok": {"name": computer()}}),
            Err(code) => error(code),
        };
        let _ = send.write_all(answer.to_string().as_bytes()).await;
        let _ = send.finish();
    }

    async fn wait_for_owner(&self, c: &Connection, request: &Value) -> Result<(), &'static str> {
        let given = request["secret"].as_str().and_then(unhex::<SECRET>);
        let (id, name) = (c.remote_id(), clean_name(request["name"].as_str().unwrap_or_default()));
        let (answer, owner) = oneshot::channel();
        let (secret, expires) = {
            let mut slot = lock(&self.code);
            let Some(code) = slot.as_mut().filter(|c| c.expires > Instant::now()) else { return Err("code_refused") };
            if !given.is_some_and(|given| same(&given, &code.secret)) {
                code.failures += 1;
                if code.failures >= MAX_FAILURES {
                    *slot = None;
                }
                return Err("code_refused");
            }
            if code.waiting.is_some() {
                return Err("code_refused");
            }
            code.waiting = Some(Waiting { id, name: name.clone(), answer });
            (code.secret, code.expires)
        };
        let accepted = tokio::select! {
            accepted = owner => accepted.unwrap_or(false),
            () = tokio::time::sleep_until(expires.into()) => false,
            _ = c.closed() => false,
        };
        {
            // Used once, whatever the answer. A newer code on screen is not this one.
            let mut slot = lock(&self.code);
            if slot.as_ref().is_some_and(|c| same(&c.secret, &secret)) {
                *slot = None;
            }
        }
        if !accepted {
            return Err("code_refused");
        }
        let mut state = lock(&self.state);
        let mut next = state.clone();
        next.phones.retain(|p| p.id != id);
        if next.phones.len() >= MAX_PHONES {
            return Err("too_many");
        }
        next.phones.push(Phone { id, name: name.clone(), added_at: now(), seen_at: now() });
        self.store.save(&next).map_err(|_| "not_saved")?;
        *state = next;
        self.store.log(&name, "vinculado");
        Ok(())
    }

    /// Closes one phone's connections, or everybody's.
    fn disconnect(&self, id: Option<EndpointId>) {
        for (other, c) in lock(&self.links).iter() {
            if id.is_none_or(|id| id == *other) {
                c.close(if id.is_some() { NOT_LINKED } else { 0 }.into(), b"closed");
            }
        }
    }

    async fn local(self: Arc<Self>, mut stream: UnixStream) {
        if stream.peer_cred().map(|c| c.uid()).ok() != Some(me()) {
            return;
        }
        let mut body = Vec::new();
        let mut limited = (&mut stream).take(4096);
        let read = limited.read_to_end(&mut body);
        if !matches!(timeout(Duration::from_secs(5), read).await, Ok(Ok(_))) {
            return;
        }
        let request: Value = serde_json::from_slice(&body).unwrap_or_default();
        let answer = self.command(request["op"].as_str().unwrap_or_default(), request["arg"].as_str().unwrap_or_default()).await;
        let answer = answer.map_or_else(|e| json!({"err": {"code": e.to_string()}}), |ok| json!({"ok": ok}));
        let _ = stream.write_all(answer.to_string().as_bytes()).await;
    }

    /// Puts a new code in place of any other.
    pub fn show_code(&self) -> Result<String> {
        let mut secret = [0; SECRET];
        getrandom::fill(&mut secret).map_err(|_| anyhow::anyhow!("random"))?;
        let expires = Instant::now() + Duration::from_secs(CODE_SECONDS);
        *lock(&self.code) = Some(Code { secret, expires, failures: 0, waiting: None });
        Ok(encode_code(self.endpoint.id(), &secret))
    }

    pub async fn command(&self, op: &str, arg: &str) -> Result<Value> {
        match op {
            "status" => {}
            "pair" => {
                {
                    let state = lock(&self.state);
                    ensure!(state.enabled, "off");
                    ensure!(state.phones.len() < MAX_PHONES, "too_many");
                }
                // The phone finds this computer through the relay it registers with.
                ensure!(timeout(Duration::from_secs(15), self.endpoint.online()).await.is_ok(), "offline");
                let text = self.show_code()?;
                let qr = qrcode::QrCode::with_error_correction_level(&text, qrcode::EcLevel::M)?;
                let cells: String = qr.to_colors().into_iter().map(|c| c.select('1', '0')).collect();
                return Ok(json!({"code": text, "width": qr.width(), "cells": cells, "seconds": CODE_SECONDS}));
            }
            "cancel" => *lock(&self.code) = None,
            "accept" | "reject" => {
                // `arg` is the phone the owner saw on screen, so the answer cannot reach another one.
                let mut code = lock(&self.code);
                let waiting = code.as_mut().and_then(|c| c.waiting.take_if(|w| w.id.to_string() == arg)).context("nobody_waiting")?;
                let _ = waiting.answer.send(op == "accept");
            }
            "remove" => {
                let id: EndpointId = arg.parse().context("unknown_phone")?;
                let name = {
                    let mut state = lock(&self.state);
                    let mut next = state.clone();
                    let at = next.phones.iter().position(|p| p.id == id).context("unknown_phone")?;
                    let phone = next.phones.remove(at);
                    self.store.save(&next)?;
                    *state = next;
                    self.disconnect(Some(id));
                    phone.name
                };
                self.store.log(&name, "quitado");
            }
            "on" => return self.enable(true),
            "off" => {
                self.enable(false)?;
                *lock(&self.code) = None;
                self.stop.notify_one();
            }
            "stop" => self.stop.notify_one(),
            _ => anyhow::bail!("unknown_op"),
        }
        Ok(self.status())
    }

    fn enable(&self, enabled: bool) -> Result<Value> {
        {
            let mut state = lock(&self.state);
            let mut next = state.clone();
            next.enabled = enabled;
            self.store.save(&next)?;
            *state = next;
        }
        Ok(self.status())
    }

    fn status(&self) -> Value {
        let state = lock(&self.state).clone();
        let connected: Vec<EndpointId> = lock(&self.links).iter().map(|(id, _)| *id).collect();
        let code = lock(&self.code);
        let code = code.as_ref().filter(|c| c.expires > Instant::now());
        let mut view = view(&state, |id| connected.contains(id));
        view["running"] = json!(true);
        view["seconds"] = json!(code.map(|c| (c.expires - Instant::now()).as_secs()));
        view["waiting"] = json!(code.and_then(|c| c.waiting.as_ref()).map(|w| json!({"id": w.id.to_string(), "name": w.name})));
        view
    }
}

/// What Settings shows.
pub fn view(state: &State, connected: impl Fn(&EndpointId) -> bool) -> Value {
    let phones: Vec<Value> = state.phones.iter()
        .map(|p| json!({"id": p.id.to_string(), "name": p.name, "seen_at": p.seen_at, "connected": connected(&p.id)}))
        .collect();
    json!({"enabled": state.enabled, "running": false, "phones": phones, "seconds": null, "waiting": null})
}

pub fn computer() -> String {
    clean_name(&std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default())
}

/// Binds the private control socket. The caller holds the lock, so a file left there is stale.
pub fn control(path: &Path) -> Result<UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}
