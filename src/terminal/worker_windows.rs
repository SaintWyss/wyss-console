//! The same worker as `worker.rs` over ConPTY, which has no descriptor to poll: one thread reads,
//! one writes and one waits for the program, and this one decides.
//!
//! ConPTY never says that the program ended: its output ends only once the pseudo console is
//! closed, and closing it waits for somebody to read what was left. So the console is closed on a
//! thread of its own, with the reader still going.
use super::{Command, Reply, Shared, contracts::*, lock};
use portable_pty::{Child, ChildKiller, CommandBuilder, MasterPty, native_pty_system};
use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};

/// How long what a finished program left unread waits for a reader before it is cut.
const LAST_OUTPUT: Duration = Duration::from_secs(2);

pub(crate) struct Wake(SyncSender<()>);
pub(crate) type Woken = Receiver<()>;
impl Wake {
    pub fn ring(&self) {
        let _ = self.0.try_send(());
    }
}
pub(crate) fn wake_pair() -> std::io::Result<(Woken, Wake)> {
    let (ring, woken) = mpsc::sync_channel(1);
    Ok((woken, Wake(ring)))
}

fn reply<T>(sender: Reply<T>, value: Result<T, TerminalError>) {
    let _ = sender.try_send(value);
}

struct Opened {
    master: Box<dyn MasterPty + Send>,
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
}

fn open(launch: Launch, cwd: PathBuf, size: TerminalSize) -> Result<Opened, TerminalError> {
    let pty = |error| TerminalError::context(ErrorCode::InternalPty, error);
    let (program, args) = nix::port::process::unshim(&launch.program, launch.args)
        .map_err(|error| TerminalError::context(ErrorCode::SpawnFailed, error))?;
    let pair = native_pty_system().openpty(size.pty()).map_err(pty)?;
    let reader = pair.master.try_clone_reader().map_err(pty)?;
    let writer = pair.master.take_writer().map_err(pty)?;
    let mut command = CommandBuilder::new(program);
    command.args(args);
    command.cwd(cwd);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    for name in launch.remove_env {
        command.env_remove(name);
    }
    for (name, value) in launch.env {
        command.env(name, value);
    }
    // `wyss-panel` is beside this program: found after everything the user has.
    if let Some(folder) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(std::path::Path::to_path_buf)) {
        let path = command.get_env("PATH").unwrap_or_default().to_owned();
        if let Ok(path) = std::env::join_paths(std::env::split_paths(&path).chain([folder])) {
            command.env("PATH", path);
        }
    }
    let child = pair
        .slave
        .spawn_command(command)
        .map_err(|error| TerminalError::context(ErrorCode::SpawnFailed, error))?;
    Ok(Opened { master: pair.master, reader, writer, child })
}

struct Write1 {
    data: Vec<u8>,
    deadline: Instant,
    reply: Reply<usize>,
}

fn write_all(mut writer: Box<dyn Write + Send>, jobs: Receiver<Write1>, shared: Arc<Shared>) {
    for job in jobs {
        if shared.stop.load(Ordering::Acquire) {
            reply(job.reply, Err(TerminalError::new(ErrorCode::AlreadyClosed)));
            continue;
        }
        let mut done = 0;
        let result = loop {
            if done == job.data.len() {
                break Ok(done);
            }
            if Instant::now() >= job.deadline {
                break Err(TerminalError::new(ErrorCode::WriteFailed).partial(done));
            }
            match writer.write(&job.data[done..]) {
                Ok(0) => break Err(TerminalError::new(ErrorCode::WriteFailed).partial(done)),
                Ok(count) => done += count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => break Err(TerminalError::context(ErrorCode::WriteFailed, error).partial(done)),
            }
        };
        reply(job.reply, result);
    }
}

/// Reads to the end, always: a console whose output nobody takes cannot be closed. What does not
/// fit waits for the window to read, until the program is over and `LAST_OUTPUT` has passed.
fn read_all(mut reader: Box<dyn Read + Send>, shared: &Shared, ended: &Mutex<Option<Instant>>) {
    let mut bytes = [0; 4096];
    loop {
        let count = match reader.read(&mut bytes) {
            Ok(0) => return,
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        };
        let mut rest = &bytes[..count];
        while !rest.is_empty() {
            let mut state = lock(&shared.data);
            if shared.stop.load(Ordering::Acquire) {
                break;
            }
            let room = state.output.remaining().min(rest.len());
            if room > 0 {
                state.output.append(&rest[..room]);
                rest = &rest[room..];
                shared.changed.notify_all();
                continue;
            }
            drop(state);
            if lock(ended).is_some_and(|at| at.elapsed() >= LAST_OUTPUT) {
                lock(&shared.data).output.truncated = true;
                break;
            }
            // ponytail: a full buffer is looked at every 5 ms; a condition of its own if it shows.
            thread::sleep(Duration::from_millis(5));
        }
    }
}

struct Done(Arc<AtomicBool>, SyncSender<()>);
impl Drop for Done {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
        let _ = self.1.try_send(());
    }
}

fn refuse(command: Command, code: ErrorCode) {
    match command {
        Command::Write { reply: sender, .. } => reply(sender, Err(TerminalError::new(code))),
        Command::Resize { reply: sender, .. } => reply(sender, Err(TerminalError::new(code))),
    }
}

fn command_error(shared: &Shared, deadline: Instant) -> Option<ErrorCode> {
    if shared.stop.load(Ordering::Acquire) || lock(&shared.data).info.state != TerminalState::Running {
        Some(ErrorCode::AlreadyClosed)
    } else if Instant::now() >= deadline {
        Some(ErrorCode::OperationTimeout)
    } else {
        None
    }
}

fn obey(command: Command, writes: &SyncSender<Write1>, master: &dyn MasterPty, shared: &Shared) {
    match command {
        Command::Write { data, deadline, reply: sender } => {
            if let Some(code) = command_error(shared, deadline) {
                return reply(sender, Err(TerminalError::new(code)));
            }
            match writes.try_send(Write1 { data, deadline, reply: sender }) {
                Ok(()) => {}
                Err(TrySendError::Full(job)) => reply(job.reply, Err(TerminalError::new(ErrorCode::Busy))),
                Err(TrySendError::Disconnected(job)) => reply(job.reply, Err(TerminalError::new(ErrorCode::WriteFailed))),
            }
        }
        Command::Resize { size, deadline, reply: sender } => {
            if let Some(code) = command_error(shared, deadline) {
                return reply(sender, Err(TerminalError::new(code)));
            }
            let result = master
                .resize(size.pty())
                .map_err(|error| TerminalError::context(ErrorCode::ResizeFailed, error))
                .map(|()| {
                    let mut state = lock(&shared.data);
                    state.info.size = size;
                    state.info.clone()
                });
            reply(sender, result);
        }
    }
}

fn fail(shared: &Shared, error: TerminalError, boot: &SyncSender<Result<TerminalInfo, TerminalError>>) {
    let mut state = lock(&shared.data);
    state.info.state = TerminalState::Failed;
    state.info.error = Some(error.code);
    state.output.eof = true;
    state.completed = true;
    drop(state);
    shared.changed.notify_all();
    let _ = boot.try_send(Err(error));
}

pub(crate) fn run(
    launch: Launch,
    cwd: PathBuf,
    size: TerminalSize,
    shared: Arc<Shared>,
    receiver: Receiver<Command>,
    woken: Woken,
    boot: SyncSender<Result<TerminalInfo, TerminalError>>,
) {
    let Opened { master, reader, writer, mut child } = match open(launch, cwd, size) {
        Ok(opened) => opened,
        Err(error) => return fail(&shared, error, &boot),
    };
    let pid = child.process_id();
    let mut killer: Box<dyn ChildKiller + Send + Sync> = child.clone_killer();
    let ended = Arc::new(Mutex::new(None));
    let exit = Arc::new(Mutex::new(None));
    let drained = Arc::new(AtomicBool::new(false));
    let (tell, news) = mpsc::sync_channel::<()>(1);
    let (writes, jobs) = mpsc::sync_channel(1);
    let started = {
        let (reading, over) = (shared.clone(), ended.clone());
        let done = Done(drained.clone(), tell.clone());
        let writing = shared.clone();
        let (over2, result) = (ended.clone(), exit.clone());
        thread::Builder::new()
            .name("wyss-pty-read".into())
            .spawn(move || {
                let _done = done;
                read_all(reader, &reading, &over);
            })
            .and_then(|_| thread::Builder::new().name("wyss-pty-write".into()).spawn(move || write_all(writer, jobs, writing)))
            .and_then(|_| {
                thread::Builder::new().name("wyss-pty-wait".into()).spawn(move || {
                    let status = child.wait().ok();
                    *lock(&result) = Some(status);
                    *lock(&over2) = Some(Instant::now());
                    let _ = tell.try_send(());
                })
            })
    };
    if let Err(error) = started {
        let _ = killer.kill();
        return fail(&shared, TerminalError::context(ErrorCode::InternalPty, error), &boot);
    }
    {
        let mut state = lock(&shared.data);
        state.info.observed_pid = pid;
        if !shared.stop.load(Ordering::Acquire) {
            state.info.state = TerminalState::Running;
        }
        reply(boot, Ok(state.info.clone()));
    }

    let mut master = Some(master);
    let mut closing: Option<Instant> = None;
    let mut escalated = false;
    loop {
        let over = lock(&ended).is_some();
        let stopping = shared.stop.load(Ordering::Acquire);
        if stopping && closing.is_none() {
            closing = Some(Instant::now());
        }
        if (over || stopping)
            && let Some(console) = master.take()
        {
            // Closing it ends every program still attached to this console, and no other.
            thread::spawn(move || drop(console));
        }
        if closing.is_some_and(|at| at.elapsed() >= Duration::from_millis(500)) && !over && !escalated {
            let _ = killer.kill();
            escalated = true;
        }
        if over && drained.load(Ordering::Acquire) {
            break;
        }
        // A finite budget, so that a stream of requests cannot starve the end.
        for _ in 0..COMMAND_CAPACITY {
            let Ok(command) = receiver.try_recv() else { break };
            match master.as_deref() {
                Some(master) => obey(command, &writes, master, &shared),
                None => refuse(command, ErrorCode::AlreadyClosed),
            }
        }
        // Two things to wait for and one wait: a request rings `woken`, the ends ring `news`.
        if master.is_some() {
            match woken.recv_timeout(Duration::from_millis(25)) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => shared.stop.store(true, Ordering::Release),
            }
        } else {
            let _ = news.recv_timeout(Duration::from_millis(25));
        }
    }
    while let Ok(command) = receiver.try_recv() {
        refuse(command, ErrorCode::AlreadyClosed);
    }
    let status = lock(&exit).take().flatten();
    let close_requested = closing.is_some();
    let mut state = lock(&shared.data);
    state.info.state = match (&status, close_requested) {
        (None, _) => TerminalState::Failed,
        (_, true) => TerminalState::Closed,
        (_, false) => TerminalState::Exited,
    };
    if status.is_none() {
        state.info.error = Some(ErrorCode::InternalPty);
    }
    state.info.exit = status.map(|exit| ProcessExit { code: exit.exit_code(), signal: None });
    state.output.eof = true;
    if close_requested {
        state.output.discard();
    }
    state.completed = true;
    drop(state);
    shared.changed.notify_all();
}
