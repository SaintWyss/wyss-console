//! What a host does: owns the terminals and the native sessions, so that they outlive the
//! window. It is called by operation name with JSON parameters, from the socket server (the
//! `--host` process) or directly (the window's own in-process host, when none could be
//! reached). The terminal service underneath is the one a window always had; this adds a
//! reader per terminal that keeps a bounded scrollback, so a client can attach at any time.
use super::{
    protocol::HostError,
    ring::{self, Ring},
};
use crate::native::service::{NativeError, NativeService, StartRequest};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak},
    time::{Duration, Instant},
};
use wyss_console::{
    contracts::identities::TerminalId,
    screen::{
        b64,
        link::{
            ByteSource, Fidelity, Health, LinkConfig, LinkError, ProcessSpawner, ScreenLink,
            Spawner, Status as ParserStatus,
        },
    },
    terminal::{
        TerminalService,
        contracts::{
            CreateTerminal, ErrorCode, Launch, TerminalError, TerminalInfo, TerminalSize,
            TerminalState,
        },
    },
};

const MAX_READ: usize = 16 * 1024;
const MAX_WAIT: Duration = Duration::from_millis(2000);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Inner {
    ring: Ring,
    /// The terminal service refused a read: the terminal is closed.
    closed: bool,
    /// The process ended and everything it printed is in the ring.
    eof: bool,
    truncated: bool,
    status: TerminalInfo,
}

struct Entry {
    title: String,
    created_at: u64,
    inner: Mutex<Inner>,
    changed: Condvar,
    /// The parser helper that keeps this terminal's screen; none when there is no helper.
    screen: Mutex<Option<Arc<ScreenLink>>>,
    input_revision: Mutex<u64>,
}

/// The host's ring as the parser link's source of bytes. It holds the entry weakly: the link must
/// never keep a closed terminal alive.
struct RingSource(Weak<Entry>);
impl ByteSource for RingSource {
    fn start(&self) -> u64 {
        self.0.upgrade().map_or(0, |e| lock(&e.inner).ring.start())
    }
    fn end(&self) -> u64 {
        self.0.upgrade().map_or(0, |e| lock(&e.inner).ring.end())
    }
    fn read(&self, from: u64, max: usize) -> (u64, Vec<u8>) {
        // One look at the ring: the offset of what came back is read from the same read.
        self.0.upgrade().map_or((from, Vec::new()), |e| {
            let r = lock(&e.inner).ring.read(from, max);
            (r.next - r.data.len() as u64, r.data)
        })
    }
}

/// The helper executable next to this one (the package's `libexec`, or a development build's
/// target directory), verified and held open (`screen::locate`): anything that does not pass is not
/// used, and what passed is what runs.
fn screen_helper() -> Option<Arc<wyss_console::screen::locate::Verified>> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    #[cfg(test)]
    {
        // A test build's artifact is whatever the build's umask made it; the rules stay as strict as
        // in production, so the artifact is normalised first.
        for name in ["wyss-screen", "../wyss-screen"] {
            let _ = nix::port::fs::set_mode(dir.join(name), 0o755);
        }
    }
    #[cfg(windows)]
    let near = ["wyss-screen.exe", "../wyss-screen.exe"].map(|name| dir.join(name));
    #[cfg(unix)]
    let near = [
        dir.join("../libexec/wyss-console/wyss-screen"),
        dir.join("wyss-screen"),
        dir.join("../wyss-screen"),
    ];
    wyss_console::screen::locate::find(&near).map(Arc::new)
}

fn health_word(h: Health) -> &'static str {
    match h {
        Health::Starting => "starting",
        Health::Healthy => "healthy",
        Health::Restarting => "restarting",
        Health::Unavailable(_) => "unavailable",
    }
}

fn fidelity_fields(fidelity: Fidelity) -> (&'static str, u64) {
    match fidelity {
        Fidelity::Exact => ("exact", 0),
        Fidelity::Gap { .. } => ("gap", 0),
        Fidelity::Tail { missing } => ("tail", missing),
        Fidelity::Unavailable => ("unavailable", 0),
    }
}

/// The three words a window shows about a terminal's parser on every read.
fn parser_brief(status: Option<&ParserStatus>) -> Value {
    let Some(s) = status else {
        return json!({"health": "unavailable", "fidelity": "unavailable", "restarts": 0});
    };
    let (fidelity, _) = fidelity_fields(s.fidelity);
    json!({"health": health_word(s.health), "fidelity": fidelity, "restarts": s.restarts})
}

/// What a window may be told about a terminal's parser: closed words and numbers.
fn parser_json(status: Option<&ParserStatus>, reason: Option<&str>) -> Value {
    let Some(s) = status else {
        return json!({"health": "unavailable", "reason": reason.unwrap_or("helper_missing"),
                      "fidelity": "unavailable", "restarts": 0, "sandbox": null});
    };
    let (fidelity, missing) = fidelity_fields(s.fidelity);
    let why = match s.health {
        Health::Unavailable(w) => Some(w),
        _ => reason.map(|_| "").and(None),
    };
    json!({
        "health": health_word(s.health),
        "reason": why.or(reason),
        "fidelity": fidelity,
        "missing_bytes": missing,
        "skipped_bytes": s.skipped,
        "restarts": s.restarts,
        "last_failure": s.last_failure,
        "sandbox": s.sandbox.map(|(layers, abi)| json!({"layers": layers, "landlock_abi": abi})),
        "helper_pid": s.helper_pid,
        "fed": s.fed,
    })
}

pub struct HostCore {
    terminals: TerminalService,
    native: Option<NativeService>,
    table: Mutex<HashMap<String, Arc<Entry>>>,
    idle_since: Mutex<Option<Instant>>,
    /// A shell standing in for the user's. Never set outside tests.
    shell: Mutex<Option<std::path::PathBuf>>,
    /// Starts the parser helper of a terminal; `None` when no helper executable was found.
    screen: Mutex<Option<Arc<dyn Spawner>>>,
}

fn terminal_error(error: &TerminalError) -> HostError {
    let code = serde_json::to_value(error.code)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "internal_pty".to_owned());
    HostError {
        code,
        reasons: Vec::new(),
        bytes_written: error.bytes_written,
    }
}
fn native_error(error: &NativeError) -> HostError {
    HostError {
        code: error.code.to_owned(),
        reasons: error.reasons.clone(),
        bytes_written: 0,
    }
}
fn bad(_: serde_json::Error) -> HostError {
    HostError::new("request_invalid")
}
fn params<T: for<'de> Deserialize<'de>>(value: Value) -> Result<T, HostError> {
    serde_json::from_value(value).map_err(bad)
}
fn to_value(value: impl serde::Serialize) -> Result<Value, HostError> {
    serde_json::to_value(value).map_err(|_| HostError::new("internal"))
}
fn terminal_id(text: &str) -> Result<TerminalId, HostError> {
    TerminalId::parse(text).map_err(|_| HostError::new("request_invalid"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    size: TerminalSize,
    cwd: Option<String>,
    title: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    terminal_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write {
    terminal_id: String,
    data: Vec<u8>,
    /// Written only if the terminal is still as that `term_screen` showed it.
    #[serde(default)]
    seen: Option<Seen>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Seen {
    at: u64,
    input: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueEdit {
    id: String,
    revision: u64,
    edit: crate::native::prompt_queue::Edit,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueSend {
    id: String,
    terminal_id: String,
    turn: crate::native::prompt_queue::TurnId,
    revision: u64,
    input_revision: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resize {
    terminal_id: String,
    size: TerminalSize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFrom {
    terminal_id: String,
    from: u64,
    #[serde(default)]
    wait_ms: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScreenRequest {
    terminal_id: String,
    #[serde(default)]
    scrollback_lines: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    sample: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restart {
    id: String,
    size: TerminalSize,
    #[serde(default)]
    plan_token: Option<String>,
    #[serde(default)]
    expected_cli_version: Option<String>,
    #[serde(default)]
    review: Option<crate::native::arsenal::InstructionReview>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    agent_id: crate::native::catalogue::AgentId,
    profile_id: Option<String>,
    #[serde(default)]
    arsenal: Option<crate::native::arsenal::ArsenalLaunch>,
}
fn entry_rows(entry: &Entry) -> u16 {
    lock(&entry.inner).status.size.rows
}
fn entry_cols(entry: &Entry) -> u16 {
    lock(&entry.inner).status.size.cols
}

fn title_ok(title: &str) -> bool {
    !title.trim().is_empty() && title.chars().count() <= 80 && !title.chars().any(char::is_control)
}

const QUEUE_AUTOSEND: bool = false;

impl HostCore {
    pub fn new(native: Option<NativeService>) -> Arc<Self> {
        Arc::new(Self {
            terminals: TerminalService::default(),
            native,
            table: Mutex::new(HashMap::new()),
            idle_since: Mutex::new(Some(Instant::now())),
            shell: Mutex::new(None),
            screen: Mutex::new(screen_helper().map(|exe| {
                Arc::new(ProcessSpawner {
                    exe,
                    require: wyss_console::screen::ipc::layer::ALL,
                }) as Arc<dyn Spawner>
            })),
        })
    }

    /// Replaces the way parser helpers are started (tests only).
    #[cfg(test)]
    pub fn use_screen_spawner(&self, spawner: Option<Arc<dyn Spawner>>) {
        *lock(&self.screen) = spawner;
    }

    #[cfg(test)]
    pub fn use_shell(&self, shell: std::path::PathBuf) {
        *lock(&self.shell) = Some(shell);
    }

    fn native(&self) -> Result<&NativeService, HostError> {
        self.native
            .as_ref()
            .ok_or_else(|| HostError::new("unavailable"))
    }

    /// Time since nothing (no terminal, no running agent) was held, or `None` while busy.
    pub fn idle_for(&self) -> Option<Duration> {
        let busy = !lock(&self.table).is_empty()
            || self.native.as_ref().is_some_and(NativeService::any_running);
        let mut since = lock(&self.idle_since);
        if busy {
            *since = None;
            None
        } else {
            Some(since.get_or_insert_with(Instant::now).elapsed())
        }
    }

    pub fn shutdown(&self) {
        let _ = self.terminals.shutdown();
    }

    /// Starts keeping the scrollback of a terminal that exists in the service.
    fn track(self: &Arc<Self>, info: TerminalInfo, title: String) {
        let id = info.terminal_id.clone();
        let entry = Arc::new(Entry {
            title,
            created_at: crate::native::store::now(),
            inner: Mutex::new(Inner {
                ring: Ring::default(),
                closed: false,
                eof: false,
                truncated: false,
                status: info,
            }),
            changed: Condvar::new(),
            screen: Mutex::new(None),
            input_revision: Mutex::new(0),
        });
        if let Some(spawner) = lock(&self.screen).clone() {
            let link = ScreenLink::start(
                spawner,
                Arc::new(RingSource(Arc::downgrade(&entry))),
                (entry_rows(&entry), entry_cols(&entry)),
                LinkConfig {
                    label: id.as_str().chars().take(7).collect(),
                    ..LinkConfig::default()
                },
            );
            *lock(&entry.screen) = Some(Arc::new(link));
        }
        lock(&self.table).insert(id.as_str().to_ascii_lowercase(), entry.clone());
        let terminals = self.terminals.clone();
        let host = Arc::downgrade(self);
        let key = id.as_str().to_ascii_lowercase();
        let _ = std::thread::Builder::new()
            .name(format!("wyss-pump-{}", &key[..8]))
            .spawn(move || {
                pump(&terminals, &id, &entry);
                // A closed terminal is not kept; one that only exited stays until closed, so
                // its last screen can still be shown.
                if lock(&entry.inner).closed
                    && let Some(host) = host.upgrade()
                {
                    lock(&host.table).remove(&key);
                }
            });
    }

    fn entry(&self, id: &str) -> Result<Arc<Entry>, HostError> {
        lock(&self.table)
            .get(&id.to_ascii_lowercase())
            .cloned()
            .ok_or_else(|| HostError::new("unknown_terminal"))
    }

    fn list(&self) -> Result<Value, HostError> {
        let mut rows: Vec<(u64, Value)> = Vec::new();
        for (key, entry) in lock(&self.table).iter() {
            let inner = lock(&entry.inner);
            let info = match self.terminals.status(&terminal_id(key)?) {
                Ok(info) if info.state == TerminalState::Closed => continue,
                Ok(info) => info,
                Err(error)
                    if matches!(
                        error.code,
                        ErrorCode::AlreadyClosed | ErrorCode::UnknownTerminal
                    ) =>
                {
                    continue;
                }
                Err(_) => inner.status.clone(),
            };
            let native = self
                .native
                .as_ref()
                .and_then(|n| n.tag_of(info.terminal_id.as_str()));
            rows.push((
                entry.created_at,
                json!({
                    "terminal": info,
                    "title": entry.title,
                    "created_at": entry.created_at,
                    "native": native,
                    "parser": parser_json(
                        lock(&entry.screen).as_ref().map(|l| l.status()).as_ref(),
                        None,
                    ),
                }),
            ));
        }
        rows.sort_by_key(|(at, row)| (*at, row["terminal"]["terminal_id"].to_string()));
        Ok(Value::Array(rows.into_iter().map(|(_, row)| row).collect()))
    }

    /// One call: a closed list of operations. Anything else is `unknown_op`.
    pub fn call(self: &Arc<Self>, op: &str, value: Value) -> Result<Value, HostError> {
        match op {
            // Placement is read from this process: the host is the one that holds the PTYs.
            "host_persistence" => {
                to_value(super::persistence::to_json(&super::persistence::here()))
            }
            "hello" => to_value(json!({
                "protocol": super::protocol::PROTOCOL,
                "version": env!("CARGO_PKG_VERSION"),
                "pid": std::process::id(),
                "native": self.native.is_some(),
                // What this host accepts beyond protocol 1, by name, so a newer window can tell
                // an older host that is kept running across an upgrade from one that is not.
                "features": super::protocol::FEATURES,
            })),

            // ---- terminals ----
            "term_create" => {
                let request: Create = params(value)?;
                let title = request
                    .title
                    .filter(|t| title_ok(t))
                    .unwrap_or_else(|| "Terminal".to_owned());
                let shell = match lock(&self.shell).clone() {
                    Some(shell) => shell,
                    None => TerminalService::user_shell().map_err(|e| terminal_error(&e))?,
                };
                let info = self
                    .terminals
                    .create_launch(
                        CreateTerminal {
                            size: request.size,
                            cwd: request.cwd,
                        },
                        Launch {
                            args: crate::terminal::shell_args(&shell),
                            program: shell,
                            env: Vec::new(),
                            remove_env: crate::native::service::SESSION_MARKERS
                                .iter()
                                .map(|n| (*n).to_owned())
                                .collect(),
                        },
                    )
                    .map_err(|e| terminal_error(&e))?;
                self.track(info.clone(), title);
                to_value(info)
            }
            "term_write" => {
                let request: Write = params(value)?;
                let id = terminal_id(&request.terminal_id)?;
                let entry = self.entry(&request.terminal_id).ok();
                let mut revision = entry.as_ref().map(|entry| lock(&entry.input_revision));
                // Nobody else writes while the revision is held, and what it printed since is in the ring.
                if let Some(seen) = &request.seen
                    && !entry.as_ref().zip(revision.as_deref()).is_some_and(|(entry, revision)| *revision == seen.input && lock(&entry.inner).ring.end() == seen.at)
                {
                    return Err(HostError::new("screen_changed"));
                }
                if let Some(revision) = revision.as_deref_mut() {
                    *revision = revision.saturating_add(1);
                }
                let written = self
                    .terminals
                    .write(&id, request.data)
                    .map_err(|e| terminal_error(&e))?;
                to_value(written)
            }
            "term_resize" => {
                let request: Resize = params(value)?;
                let info = self
                    .terminals
                    .resize(&terminal_id(&request.terminal_id)?, request.size)
                    .map_err(|e| terminal_error(&e))?;
                // The PTY's size is the one size there is; the parser follows what it ended as.
                if let Ok(entry) = self.entry(&request.terminal_id)
                    && let Some(link) = lock(&entry.screen).clone()
                {
                    // Tied to the stream: what the ring holds now was written before this size.
                    let at = lock(&entry.inner).ring.end();
                    link.resize(info.size.rows, info.size.cols, at);
                }
                to_value(info)
            }
            "term_close" => {
                let request: Target = params(value)?;
                let id = terminal_id(&request.terminal_id)?;
                let closed = self.terminals.close(&id);
                // Whatever the answer, the host keeps nothing for a terminal the client closed.
                let removed = lock(&self.table).remove(&request.terminal_id.to_ascii_lowercase());
                // Its parser helper ends with it (the link joins its threads: no lock is held).
                if let Some(entry) = removed {
                    let link = lock(&entry.screen).take();
                    drop(link);
                }
                to_value(closed.map_err(|e| terminal_error(&e))?)
            }
            "term_status" => {
                let request: Target = params(value)?;
                to_value(
                    self.terminals
                        .status(&terminal_id(&request.terminal_id)?)
                        .map_err(|e| terminal_error(&e))?,
                )
            }
            "term_read" => {
                let request: ReadFrom = params(value)?;
                self.read(&request)
            }
            "term_list" => self.list(),
            "term_screen" => {
                let request: ScreenRequest = params(value)?;
                self.screen(&request)
            }

            // ---- native sessions ----
            "native_launcher" => to_value(self.native()?.launcher()),
            "native_preview" => {
                let request: Preview = params(value)?;
                to_value(
                    self.native()?
                        .preview(
                            request.agent_id,
                            request.profile_id.as_deref(),
                            request.arsenal.as_ref(),
                        )
                        .map_err(|e| native_error(&e))?,
                )
            }
            "native_start" => {
                let request: StartRequest = params(value)?;
                let reply = self
                    .native()?
                    .start(&self.terminals, request)
                    .map_err(|e| native_error(&e))?;
                self.track_native(
                    &reply.terminal,
                    &reply.session.session.agent_name,
                    &reply.session.session.project,
                );
                to_value(reply)
            }
            "native_restart" => {
                let request: Restart = params(value)?;
                let reply = self
                    .native()?
                    .restart_with_review(
                        &self.terminals,
                        &request.id,
                        request.size,
                        request.plan_token,
                        request.expected_cli_version,
                        request.review,
                    )
                    .map_err(|e| native_error(&e))?;
                self.track_native(
                    &reply.terminal,
                    &reply.session.session.agent_name,
                    &reply.session.session.project,
                );
                to_value(reply)
            }
            "native_sessions" => {
                let request: Sample = params(value)?;
                let mut sessions = self.native()?.sessions(&self.terminals, request.sample);
                // Up to 50 KB each, and no reader of the list uses it: enough of them would not fit in an answer.
                for view in &mut sessions {
                    view.session.arsenal = None;
                }
                to_value(sessions)
            }
            "native_activity" => {
                let mut activity = self.native()?.activity(&self.terminals);
                for session in &mut activity.sessions {
                    if let Some(entry) = session.terminal_id.as_deref().and_then(|tid| self.entry(tid).ok()) {
                        session.input_revision = Some(*lock(&entry.input_revision));
                    }
                }
                to_value(activity)
            }
            "native_queue" => {
                let request: Id = params(value)?;
                to_value(self.native()?.queue(&request.id).map_err(|e| native_error(&e))?)
            }
            "native_queue_edit" => {
                let request: QueueEdit = params(value)?;
                to_value(self.native()?.edit_queue(&request.id, request.revision, request.edit)
                    .map_err(|e| native_error(&e))?)
            }
            "native_queue_send" => self.send_queue(params(value)?),
            "native_stop" => {
                let request: Id = params(value)?;
                self.native()?
                    .stop(&self.terminals, &request.id)
                    .map_err(|e| native_error(&e))?;
                Ok(Value::Null)
            }
            "native_forget" => {
                let request: Id = params(value)?;
                self.native()?
                    .forget(&request.id)
                    .map_err(|e| native_error(&e))?;
                Ok(Value::Null)
            }
            _ => Err(HostError::new("unknown_op")),
        }
    }

    fn send_queue(&self, request: QueueSend) -> Result<Value, HostError> {
        // The end-of-turn file is writable by the agent itself and a draft in the composer is not
        // detected, so a send could run unattended in bypass mode. Off until the idle screen is verified.
        if !QUEUE_AUTOSEND {
            return Err(HostError::new("queue_unsafe"));
        }
        use crate::screen::terminal::mode::BRACKETED_PASTE;
        let entry = self.entry(&request.terminal_id)?;
        let link = lock(&entry.screen).clone().ok_or_else(|| HostError::new("queue_unsafe"))?;
        let snap = link.snapshot(0, Duration::from_millis(500)).map_err(|_| HostError::new("queue_unsafe"))?;
        if snap.status.health != Health::Healthy || snap.status.fidelity != Fidelity::Exact
            || snap.body.modes & BRACKETED_PASTE == 0
        {
            return Err(HostError::new("queue_unsafe"));
        }
        // Another client or this window can type after arming. Check and serialize all input
        // against the same terminal the owner armed, and refuse an out-of-date parser snapshot.
        let revision = lock(&entry.input_revision);
        if *revision != request.input_revision || snap.at != lock(&entry.inner).ring.end() {
            return Err(HostError::new("queue_unsafe"));
        }
        to_value(self.native()?.send_queue(
            &self.terminals, &request.id, &terminal_id(&request.terminal_id)?,
            request.turn, request.revision,
        ).map_err(|e| native_error(&e))?)
    }

    /// An agent's terminal is kept like any other, titled by what it runs.
    fn track_native(self: &Arc<Self>, info: &TerminalInfo, agent: &str, project: &str) {
        let folder = project.split(std::path::is_separator).rfind(|p| !p.is_empty()).unwrap_or("/");
        self.track(info.clone(), format!("{agent} · {folder}"));
    }

    /// The screen a window attaches to: the repaint that redraws it, where in the output it is,
    /// and what is and is not known about it. Never writes to the terminal.
    fn screen(&self, request: &ScreenRequest) -> Result<Value, HostError> {
        let entry = self.entry(&request.terminal_id)?;
        let Some(link) = lock(&entry.screen).clone() else {
            return Ok(json!({"available": false, "reason": "helper_missing",
                             "parser": parser_json(None, Some("helper_missing"))}));
        };
        // Bounded: the answer travels in one protocol frame.
        let lines = request.scrollback_lines.unwrap_or(500).min(1000);
        // Before the screen: a key typed meanwhile makes it out of date.
        let input = *lock(&entry.input_revision);
        match link.snapshot(lines, Duration::from_secs(6)) {
            Ok(snap) if snap.body.repaint.len() <= 600 * 1024 => {
                let b = &snap.body;
                let parser = parser_json(Some(&snap.status), None);
                Ok(json!({
                    "available": true,
                    "at": snap.at,
                    "input": input,
                    "size": {"rows": b.rows, "cols": b.cols},
                    "alt_active": b.alt_active,
                    "title": b.title,
                    "repaint": b64::encode(&b.repaint),
                    "history": {
                        "included": b.scrollback_included,
                        "omitted": b.scrollback_omitted,
                        "evicted": b.history_evicted,
                    },
                    "refused": {
                        "clipboard": b.counters.clipboard,
                        "hyperlink": b.counters.hyperlink,
                        "window_op": b.counters.window_op,
                        "query": b.counters.query,
                        "oversized": b.counters.oversized,
                        "string": b.counters.string,
                        "invalid_utf8": b.counters.invalid_utf8,
                    },
                    "parser": parser,
                }))
            }
            Ok(snap) => Ok(json!({"available": false, "reason": "too_large",
                                  "parser": parser_json(Some(&snap.status), None)})),
            Err(error) => {
                let reason = match error {
                    LinkError::Unavailable(why) => why,
                    LinkError::Timeout => "timeout",
                };
                Ok(json!({"available": false, "reason": reason,
                          "parser": parser_json(Some(&link.status()), Some(reason))}))
            }
        }
    }

    fn read(&self, request: &ReadFrom) -> Result<Value, HostError> {
        let entry = self.entry(&request.terminal_id)?;
        let deadline = Instant::now() + Duration::from_millis(request.wait_ms).min(MAX_WAIT);
        let mut inner = lock(&entry.inner);
        // A long read waits for something new; a short one answers at once.
        while inner.ring.end() <= request.from && !inner.eof && !inner.closed {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            inner = entry
                .changed
                .wait_timeout(inner, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        let read = inner.ring.read(request.from, MAX_READ);
        let finished = read.next >= inner.ring.end();
        let answer = json!({
            "data": read.data,
            "next": read.next,
            "truncated": read.truncated || inner.truncated,
            "eof": inner.eof && finished,
            "closed": inner.closed && finished,
            "status": inner.status,
        });
        drop(inner);
        // The parser's health rides on every read (a status the window already waits for): no
        // extra call, no extra wake-up per terminal.
        let mut answer = answer;
        answer["parser"] = {
            let link = lock(&entry.screen).clone();
            parser_brief(link.as_ref().map(|l| l.status()).as_ref())
        };
        Ok(answer)
    }
}

/// Reads one terminal's output into its ring until the terminal is closed or its process has
/// ended and been drained.
fn pump(terminals: &TerminalService, id: &TerminalId, entry: &Entry) {
    let mut ack = None;
    loop {
        match terminals.read(id, ack.as_ref()) {
            Ok(out) => {
                ack = out.batch_id.clone();
                let had = !out.data.is_empty();
                let running = matches!(
                    out.status.state,
                    wyss_console::terminal::contracts::TerminalState::Running
                        | wyss_console::terminal::contracts::TerminalState::Starting
                );
                let done = out.eof && !running && !had;
                {
                    let mut inner = lock(&entry.inner);
                    inner.ring.push(&out.data);
                    inner.truncated |= out.truncated;
                    inner.status = out.status;
                    inner.eof = done;
                }
                entry.changed.notify_all();
                if had && let Some(link) = lock(&entry.screen).clone() {
                    link.wake();
                }
                if done {
                    // Its last bytes are in the ring; the reader holds nothing more.
                    return;
                }
                // Nothing came: wait for the terminal to have something (or to end), once,
                // instead of asking again every few milliseconds. A second at most, so that
                // whatever is only visible to a read (its status) is never older than that.
                if !had {
                    let _ = terminals.wait_for_output(id, Duration::from_secs(1));
                }
            }
            Err(error) => {
                let mut inner = lock(&entry.inner);
                inner.closed = error.code == ErrorCode::AlreadyClosed
                    || error.code == ErrorCode::UnknownTerminal;
                inner.eof = true;
                drop(inner);
                entry.changed.notify_all();
                return;
            }
        }
    }
}

#[allow(dead_code)]
const _RING_CAPACITY: usize = ring::CAPACITY;

#[cfg(test)]
mod listing_tests {
    use super::*;

    #[test]
    #[cfg_attr(windows, ignore = "a fixture of Linux: a shell script, a POSIX path or permission bits")]
    fn closed_terminals_are_not_restored_even_when_the_output_pump_already_ended() {
        let host = HostCore::new(None);
        let info = host
            .terminals
            .create_launch(
                CreateTerminal {
                    size: TerminalSize { rows: 24, cols: 80 },
                    cwd: None,
                },
                Launch {
                    program: "/bin/sh".into(),
                    args: vec!["-c".into(), "printf fixture".into()],
                    env: vec![],
                    remove_env: vec![],
                },
            )
            .unwrap();
        let id = info.terminal_id.clone();
        host.track(info, "Fixture".into());
        let entry = host.entry(id.as_str()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !lock(&entry.inner).eof {
            assert!(Instant::now() < deadline, "fixture output did not end");
            std::thread::sleep(Duration::from_millis(1));
        }
        // Exited terminals keep their last output. Closing them is a different state.
        assert_eq!(host.list().unwrap().as_array().unwrap().len(), 1);
        host.terminals.close(&id).unwrap();
        assert!(host.list().unwrap().as_array().unwrap().is_empty());
    }
}
