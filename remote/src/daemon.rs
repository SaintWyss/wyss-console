//! The computer's side: lets linked phones make a closed list of requests to the terminal host.
use crate::{
    CODE_SECONDS, LINK, MAX_ANSWER, MAX_REQUEST, NOT_LINKED, PAIR, SECRET, clean_name, encode_code, inbox,
    store::{MAX_PHONES, Phone, State, Store, now},
    unhex,
};
use anyhow::{Context, Result, ensure};
use base64::Engine;
use iroh::{
    Endpoint, EndpointId, RelayMode, SecretKey,
    endpoint::{Connection, Incoming, QuicTransportConfig, presets},
};
use nix::port::net::{UnixListener, UnixStream, peer_is_me, wait_connection};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::{
    sync::{Notify, Semaphore, mpsc, oneshot, watch},
    time::timeout,
};

const MAX_FAILURES: u32 = 5;
const HANDSHAKES: usize = 32;
/// Those with a code to try, apart: they cannot take the place of linked phones.
const PAIRING: usize = 4;
const STREAMS: u32 = 16;
/// A phone that stops reading a terminal gives its size back after this.
const SIZE_LEASE: Duration = Duration::from_secs(15);
const TICK: Duration = Duration::from_secs(5);
/// How long a phone waits for news in one request, and how often the host is asked meanwhile.
const WATCH: Duration = Duration::from_secs(240);
const WATCH_STEP: Duration = Duration::from_secs(3);
/// A launch may run commands for minutes before it starts.
const LAUNCH: Duration = Duration::from_secs(300);
/// One piece of the app: small enough to arrive in time over a slow network.
const PIECE: u64 = 128 * 1024;
/// How long the host has for one answer.
const HOST: Duration = Duration::from_secs(12);

/// Which of a phone's two keys a connection was made with.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Full,
    Watcher,
}

fn role(state: &State, id: EndpointId) -> Option<(&Phone, Role)> {
    state.phones.iter().find_map(|p| match id {
        _ if p.id == id => Some((p, Role::Full)),
        _ if p.watcher == Some(id) => Some((p, Role::Watcher)),
        _ => None,
    })
}

/// Everything a linked phone can ask the host. Stopping the host, starting an agent of its own
/// making, credentials and settings are not here on purpose.
pub fn allowed(op: &str) -> bool {
    matches!(op, "term_list" | "term_read" | "term_write" | "term_resize" | "term_screen" | "term_create" | "term_close" | "native_activity")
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
    /// Each with the phone it belongs to.
    links: Mutex<Vec<(EndpointId, Role, Connection)>>,
    /// The window's program, asked for the saved launches.
    console: PathBuf,
    /// The app for the phones that was installed with this program, and the number of its version.
    app: PathBuf,
    launching: tokio::sync::Mutex<()>,
    /// One voice at a time: the speech program takes the whole card.
    hearing: tokio::sync::Mutex<()>,
    /// Told each time a phone loses its access.
    revoked: watch::Sender<()>,
    leases: Mutex<HashMap<String, Lease>>,
    handshakes: Arc<Semaphore>,
    pairings: Semaphore,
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
    pub fn new(endpoint: Endpoint, store: Store, host: PathBuf, console: PathBuf) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            state: Mutex::new(store.state()?),
            app: console.with_file_name("../app"),
            endpoint, store, host, console,
            launching: tokio::sync::Mutex::default(),
            hearing: tokio::sync::Mutex::default(),
            revoked: watch::Sender::new(()),
            code: Mutex::default(),
            links: Mutex::default(),
            leases: Mutex::default(),
            handshakes: Arc::new(Semaphore::new(HANDSHAKES)),
            pairings: Semaphore::new(PAIRING),
            stop: Notify::new(),
        }))
    }

    /// Accepts phones until access is turned off or there is nobody left to wait for.
    pub async fn run(self: &Arc<Self>, control: UnixListener) {
        let mut control = listen(control);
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
                Some(stream) = control.recv() => {
                    let daemon = self.clone();
                    tokio::spawn(async move { daemon.local(stream).await; });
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
                drop(permit);
                let expected = lock(&self.code).as_ref().is_some_and(|c| c.expires > Instant::now());
                let Some(_place) = self.pairings.try_acquire().ok().filter(|_| expected) else {
                    c.close(0u32.into(), b"no code");
                    return;
                };
                self.pairing(&c).await;
                // Leave the phone time to read the answer; it is the one that closes.
                let _ = timeout(Duration::from_secs(5), c.closed()).await;
                c.close(0u32.into(), b"done");
            }
            LINK => {
                // Checked and registered under the same lock: removing a phone cannot miss it.
                let known = {
                    let state = lock(&self.state);
                    let known = role(&state, c.remote_id()).filter(|_| state.enabled).map(|(p, role)| (p.id, p.name.clone(), role));
                    if let Some((id, _, role)) = &known {
                        let mut links = lock(&self.links);
                        // One for each key is all a phone needs.
                        for (_, _, old) in links.iter().filter(|(phone, other, _)| phone == id && other == role) {
                            old.close(0u32.into(), b"replaced");
                        }
                        links.push((*id, *role, c.clone()));
                    }
                    known
                };
                drop(permit);
                let Some((id, name, role)) = known else {
                    c.close(NOT_LINKED.into(), b"not linked");
                    return;
                };
                let who = if role == Role::Full { name } else { format!("{name} (avisos)") };
                self.store.log(&who, "conectado");
                self.serve(&c).await;
                let conn = c.stable_id();
                lock(&self.links).retain(|(_, _, other)| other.stable_id() != conn);
                self.give_back(|lease| lease.conn == conn).await;
                if role == Role::Full {
                    self.seen(id);
                }
                self.store.log(&who, "desconectado");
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
                let _ = timeout(Duration::from_secs(20), send.write_all(answer.to_string().as_bytes())).await;
                let _ = send.finish();
            });
        }
    }

    fn welcome(&self, c: &Connection) -> bool {
        let state = lock(&self.state);
        state.enabled && role(&state, c.remote_id()).is_some()
    }

    /// Ends when the phone loses its access; a connection that only dropped does not end it.
    async fn unwelcome(&self, c: &Connection) {
        let mut revoked = self.revoked.subscribe();
        while self.welcome(c) {
            let _ = revoked.changed().await;
        }
    }

    async fn request(&self, c: &Connection, body: &[u8]) -> Value {
        // The connection of a removed phone is closed; a request already read stops here.
        if !self.welcome(c) {
            return error("not_linked");
        }
        let Some((phone, role)) = role(&lock(&self.state), c.remote_id()).map(|(p, role)| (p.id, role)) else {
            return error("not_linked");
        };
        let Ok(Value::Object(mut request)) = serde_json::from_slice(body) else { return error("bad_request") };
        let params = request.remove("params").unwrap_or_else(|| json!({}));
        let Some(op) = request.get("op").and_then(Value::as_str) else { return error("bad_request") };
        let terminal = params["terminal_id"].as_str().unwrap_or_default().to_owned();
        if op == "watch" {
            return tokio::select! {
                answer = self.watch(&params) => answer,
                _ = c.closed() => error("not_linked"),
            };
        }
        if role == Role::Watcher {
            return error("not_allowed");
        }
        match op {
            "hello" => json!({"ok": {"name": computer()}}),
            "leave" => {
                let conn = c.stable_id();
                self.release(|id, lease| id == terminal && lease.conn == conn).await;
                json!({"ok": null})
            }
            "watcher" => self.set_watcher(phone, &params),
            "app" => json!({"ok": self.app()}),
            "app_read" => self.app_read(&params).unwrap_or_else(|| error("bad_request")),
            "send" => self.receive(&params).unwrap_or_else(error),
            "voice" => match params["id"].as_str() {
                Some(id) => {
                    let Ok(_one) = self.hearing.try_lock() else { return error("hearing") };
                    let (dir, handy) = (self.store.path("inbox"), inbox::handy());
                    // Without access it is stopped, as a launch is.
                    tokio::select! {
                        biased;
                        () = self.unwelcome(c) => error("not_linked"),
                        said = inbox::words(&dir, id, &handy) => said.map_or_else(error, |text| json!({"ok": text})),
                    }
                }
                None => error("bad_request"),
            },
            "launches" => self.launches(&["launches"]).await,
            "launch" if !params["root"].is_null() && !params["root"].is_string() => error("bad_request"),
            "launch" => match params["id"].as_str() {
                Some(id) => {
                    let Ok(_one) = self.launching.try_lock() else { return error("busy") };
                    let args: Vec<&str> = ["launch", id].into_iter().chain(params["root"].as_str()).collect();
                    // It may take minutes: without access it is stopped before it opens anything.
                    tokio::select! {
                        biased;
                        () = self.unwelcome(c) => error("not_linked"),
                        answer = self.launches(&args) => answer,
                    }
                }
                None => error("bad_request"),
            },
            "projects" | "arsenal" | "presets" | "settings" => self.launches(&[op]).await,
            "setting" => match (params["name"].as_str(), params["value"].as_str()) {
                // Without access it is stopped, as a launch is.
                (Some(name), Some(value)) => {
                    let args = [op, name, value];
                    tokio::select! {
                        biased;
                        () = self.unwelcome(c) => error("not_linked"),
                        answer = self.launches(&args) => answer,
                    }
                }
                _ => error("bad_request"),
            },
            "project" | "sheet" | "chapter" => match (params["id"].as_str(), params["name"].as_str()) {
                (Some(id), Some(name)) if op == "chapter" => self.launches(&[op, id, name]).await,
                (Some(id), None) if op != "chapter" => self.launches(&[op, id]).await,
                _ => error("bad_request"),
            },
            // A shell in the owner's folder. What else the host accepts here is not for a phone.
            "term_create" => self.host(op, json!({"size": params["size"]})).await,
            op if !allowed(op) => error("not_allowed"),
            "term_resize" => self.resize(c, &terminal, params).await,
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

    /// `wyss-console remote …`: the window's own code reads the pages, and checks and opens a launch.
    async fn launches(&self, args: &[&str]) -> Value {
        let run = tokio::process::Command::new(&self.console)
            .arg("remote").args(args).current_dir("/")
            .stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null())
            .kill_on_drop(true).output();
        match timeout(LAUNCH, run).await {
            // The phone drops the whole link with an answer over its limit.
            Ok(Ok(out)) if out.stdout.len() > MAX_ANSWER => error("too_big"),
            Ok(Ok(out)) => serde_json::from_slice(&out.stdout).unwrap_or_else(|_| error("outcome_unknown")),
            Ok(Err(_)) => error("internal"),
            Err(_) => error("outcome_unknown"),
        }
    }

    /// The version of the app this computer can hand over, if any.
    fn app(&self) -> Option<Value> {
        let code: u32 = std::fs::read_to_string(self.app.join("version")).ok()?.trim().parse().ok()?;
        let size = std::fs::metadata(self.app.join("wyss-console.apk")).ok()?.len();
        Some(json!({"code": code, "size": size}))
    }

    fn app_read(&self, params: &Value) -> Option<Value> {
        let mut file = std::fs::File::open(self.app.join("wyss-console.apk")).ok()?;
        let from = params["from"].as_u64()?;
        let left = file.metadata().ok()?.len().checked_sub(from).filter(|left| *left > 0)?;
        let mut piece = vec![0; left.min(PIECE) as usize];
        file.seek(SeekFrom::Start(from)).ok()?;
        file.read_exact(&mut piece).ok()?;
        Some(json!({"ok": base64::engine::general_purpose::STANDARD.encode(piece)}))
    }

    /// One piece of a photo or a voice, and where it is being kept.
    fn receive(&self, params: &Value) -> Result<Value, &'static str> {
        let (Some(kind), Some(from), Some(data)) = (params["kind"].as_str(), params["from"].as_u64(), params["data"].as_str()) else { return Err("bad_request") };
        let id = match &params["id"] {
            Value::Null => None,
            id => Some(id.as_str().ok_or("bad_request")?),
        };
        let data = base64::engine::general_purpose::STANDARD.decode(data).map_err(|_| "bad_request")?;
        let (id, path) = inbox::add(&self.store.path("inbox"), kind, id, params["name"].as_str().unwrap_or_default(), from, &data)?;
        Ok(json!({"ok": {"id": id, "path": path}}))
    }

    /// Gives a phone's second key its place, or takes it away.
    fn set_watcher(&self, phone: EndpointId, params: &Value) -> Value {
        let watcher = match &params["id"] {
            Value::Null => None,
            id => match id.as_str().and_then(|id| id.parse::<EndpointId>().ok()) {
                Some(id) => Some(id),
                None => return error("bad_request"),
            },
        };
        let mut state = lock(&self.state);
        let mut next = state.clone();
        if watcher.is_some_and(|id| role(&next, id).is_some_and(|(p, role)| p.id != phone || role == Role::Full)) {
            return error("bad_request");
        }
        let Some(entry) = next.phones.iter_mut().find(|p| p.id == phone) else { return error("not_linked") };
        if entry.watcher != watcher {
            entry.watcher = watcher;
            if self.store.save(&next).is_err() {
                return error("not_saved");
            }
            *state = next;
            for (id, role, c) in lock(&self.links).iter() {
                if *id == phone && *role == Role::Watcher {
                    c.close(NOT_LINKED.into(), b"closed");
                }
            }
        }
        json!({"ok": null})
    }

    /// Answers when the agents that finished or wait are not the ones in `known`.
    async fn watch(&self, params: &Value) -> Value {
        let known: HashSet<&str> = params["known"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let start = Instant::now();
        loop {
            let activity = self.host("native_activity", json!({})).await;
            let Some(sessions) = activity["ok"]["sessions"].as_array() else { return error("host_unavailable") };
            let mut items: Vec<Value> = sessions.iter().filter_map(news).collect();
            let now: HashSet<&str> = items.iter().filter_map(|i| i["key"].as_str()).collect();
            if now != known || start.elapsed() > WATCH {
                let list = self.host("term_list", json!({})).await;
                for item in &mut items {
                    let title = list["ok"].as_array().into_iter().flatten()
                        .find(|t| t["terminal"]["terminal_id"] == item["terminal_id"]).map(|t| t["title"].clone());
                    item["title"] = title.unwrap_or_default();
                }
                return json!({"ok": {"items": items}});
            }
            tokio::time::sleep(WATCH_STEP).await;
        }
    }

    async fn size(&self, terminal: &str) -> Option<Value> {
        self.host("term_status", json!({"terminal_id": terminal})).await["ok"].get("size").cloned()
    }

    async fn resize(&self, c: &Connection, terminal: &str, params: Value) -> Value {
        let Some(current) = self.size(terminal).await else { return error("unknown_terminal") };
        if !self.welcome(c) {
            return error("not_linked");
        }
        let answer = self.host("term_resize", params).await;
        if let Some(size) = answer["ok"].get("size") {
            let mut leases = lock(&self.leases);
            // Another phone's size is not the computer's: what is given back stays the same.
            let before = leases.get(terminal).filter(|l| l.phone == current).map_or(current, |l| l.before.clone());
            leases.insert(terminal.to_owned(), Lease { before, phone: size.clone(), conn: c.stable_id(), seen: Instant::now() });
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
        let (path, body) = (self.host.clone(), json!({"op": op, "params": params}).to_string());
        let call = tokio::task::spawn_blocking(move || exchange(&path, body.as_bytes()));
        match timeout(HOST, call).await {
            Ok(Ok(Ok(value))) => value,
            Ok(Ok(Err(code))) => error(code),
            _ => error("outcome_unknown"),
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
            biased;
            accepted = owner => accepted.unwrap_or(false),
            () = tokio::time::sleep_until(expires.into()) => false,
            _ = c.closed() => false,
        };
        {
            // Spent too when nobody answered. A newer code on screen is not this one.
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
        // The key kept without a fingerprint never becomes one that can do everything.
        if role(&next, id).is_some_and(|(_, role)| role == Role::Watcher) {
            return Err("code_refused");
        }
        next.phones.retain(|p| p.id != id);
        if next.phones.len() >= MAX_PHONES {
            return Err("too_many");
        }
        next.phones.push(Phone { id, name: name.clone(), added_at: now(), seen_at: now(), watcher: None });
        self.store.save(&next).map_err(|_| "not_saved")?;
        *state = next;
        self.store.log(&name, "vinculado");
        Ok(())
    }

    /// Closes one phone's connections, or everybody's.
    fn disconnect(&self, id: Option<EndpointId>) {
        for (other, _, c) in lock(&self.links).iter() {
            if id.is_none_or(|id| id == *other) {
                c.close(if id.is_some() { NOT_LINKED } else { 0 }.into(), b"closed");
            }
        }
        self.revoked.send_replace(());
    }

    async fn local(self: Arc<Self>, stream: UnixStream) {
        let Ok(Some((mut stream, body))) = tokio::task::spawn_blocking(move || question(stream)).await else { return };
        let request: Value = serde_json::from_slice(&body).unwrap_or_default();
        let answer = self.command(request["op"].as_str().unwrap_or_default(), request["arg"].as_str().unwrap_or_default()).await;
        let answer = answer.map_or_else(|e| json!({"err": {"code": e.to_string()}}), |ok| json!({"ok": ok}));
        let _ = tokio::task::spawn_blocking(move || stream.write_all(answer.to_string().as_bytes())).await;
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
                let waiting = code.as_mut().filter(|c| c.expires > Instant::now())
                    .and_then(|c| c.waiting.take_if(|w| w.id.to_string() == arg)).context("nobody_waiting")?;
                // Used once, whatever the answer: nobody else fits in after it.
                *code = None;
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
                // Now, and not when the loop gets to it.
                self.disconnect(None);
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
        let connected: Vec<EndpointId> = lock(&self.links).iter().filter(|(_, role, _)| *role == Role::Full).map(|(id, _, _)| *id).collect();
        let code = lock(&self.code);
        let code = code.as_ref().filter(|c| c.expires > Instant::now());
        let mut view = view(&state, |id| connected.contains(id));
        view["running"] = json!(true);
        view["seconds"] = json!(code.map(|c| (c.expires - Instant::now()).as_secs()));
        view["waiting"] = json!(code.and_then(|c| c.waiting.as_ref()).map(|w| json!({"id": w.id.to_string(), "name": w.name})));
        view
    }
}

/// An agent that finished or waits for its owner. The key changes with each turn.
fn news(session: &Value) -> Option<Value> {
    let turn = &session["turn"];
    let signal = turn["signal"].as_str().or_else(|| session["signal"].as_str())?;
    let kind = match signal {
        "done" => "done",
        "question" | "blocked" => "waiting",
        _ => return None,
    };
    let terminal = session["terminal_id"].as_str()?;
    Some(json!({"key": format!("{terminal}:{kind}:{}", turn["id"]), "terminal_id": terminal, "kind": kind}))
}

/// What Settings shows.
pub fn view(state: &State, connected: impl Fn(&EndpointId) -> bool) -> Value {
    let phones: Vec<Value> = state.phones.iter()
        .map(|p| json!({"id": p.id.to_string(), "name": p.name, "seen_at": p.seen_at, "connected": connected(&p.id)}))
        .collect();
    json!({"enabled": state.enabled, "running": false, "phones": phones, "seconds": null, "waiting": null})
}

pub fn computer() -> String {
    clean_name(&nix::port::hostname())
}

/// The host's answer to one request. Windows has no asynchronous local sockets: both systems use
/// these, on a thread, with a limit for each wait.
fn exchange(path: &Path, body: &[u8]) -> Result<Value, &'static str> {
    let mut s = UnixStream::connect(path).map_err(|_| "host_unavailable")?;
    if !peer_is_me(&s) {
        return Err("host_unavailable");
    }
    s.set_read_timeout(Some(HOST)).and_then(|()| s.set_write_timeout(Some(HOST))).map_err(|_| "host_unavailable")?;
    let mut frame = (body.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(body);
    s.write_all(&frame).map_err(|_| "host_unavailable")?;
    let mut length = [0; 4];
    s.read_exact(&mut length).map_err(|_| "outcome_unknown")?;
    let length = u32::from_be_bytes(length) as usize;
    if length > MAX_ANSWER {
        return Err("outcome_unknown");
    }
    let mut answer = vec![0; length];
    s.read_exact(&mut answer).map_err(|_| "outcome_unknown")?;
    serde_json::from_slice(&answer).map_err(|_| "outcome_unknown")
}

/// What a program of this user asks through the control socket; nobody else is heard.
fn question(mut stream: UnixStream) -> Option<(UnixStream, Vec<u8>)> {
    const WAIT: Duration = Duration::from_secs(5);
    if !peer_is_me(&stream) {
        return None;
    }
    // Windows hands over the connection as the listener is: without waiting.
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(WAIT)).ok()?;
    stream.set_write_timeout(Some(WAIT)).ok()?;
    let mut body = Vec::new();
    (&mut stream).take(4096).read_to_end(&mut body).ok()?;
    Some((stream, body))
}

/// Takes the connections of the control socket until nobody receives them.
fn listen(control: UnixListener) -> mpsc::Receiver<UnixStream> {
    let (send, receive) = mpsc::channel(8);
    std::thread::spawn(move || {
        while !send.is_closed() {
            wait_connection(&control, 250);
            if let Ok((stream, _)) = control.accept() && send.blocking_send(stream).is_err() {
                break;
            }
        }
    });
    receive
}

/// Binds the private control socket. The caller holds the lock, so a file left there is stale.
pub fn control(path: &Path) -> Result<UnixListener> {
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    // On Windows its folder is the one that is closed.
    #[cfg(unix)]
    nix::port::fs::set_mode(path, 0o600)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}
