//! `wyss-remote serve` keeps the link; `wyss-remote ctl OP [ARG]` prints one JSON answer for Settings.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::{fs::{MetadataExt, OpenOptionsExt}, net::UnixStream, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use wyss_remote::{daemon, store::{Store, private_dir}};

fn runtime() -> Result<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).context("no XDG_RUNTIME_DIR")?;
    let dir = dir.join("wyss-console");
    private_dir(&dir)?;
    Ok(dir)
}

fn try_lock(store: &Store) -> Result<Option<File>> {
    let file = OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(store.path("lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

fn ask(op: &str, arg: &str) -> Result<Value> {
    let mut s = UnixStream::connect(runtime()?.join("remote.sock"))?;
    s.set_read_timeout(Some(Duration::from_secs(20)))?;
    s.write_all(json!({"op": op, "arg": arg}).to_string().as_bytes())?;
    s.shutdown(std::net::Shutdown::Write)?;
    let mut answer = String::new();
    s.take(1 << 20).read_to_string(&mut answer)?;
    Ok(serde_json::from_str(&answer)?)
}

/// The build a running process was started from: an update replaces the file.
fn build() -> Result<String> {
    let meta = std::fs::metadata("/proc/self/exe")?;
    Ok(format!("{}:{}", meta.dev(), meta.ino()))
}

fn ensure_running(store: &Store) -> Result<()> {
    if ask("status", "").is_ok() {
        if std::fs::read_to_string(store.path("build")).ok() == Some(build()?) {
            return Ok(());
        }
        let _ = ask("stop", "");
    }
    let start = Instant::now();
    while try_lock(store)?.is_none() {
        ensure!(start.elapsed() < Duration::from_secs(10), "busy");
        std::thread::sleep(Duration::from_millis(50));
    }
    Command::new(std::env::current_exe()?)
        .arg("serve").current_dir("/").process_group(0)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn()?;
    while ask("status", "").is_err() {
        ensure!(start.elapsed() < Duration::from_secs(15), "not_started");
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

fn ctl(op: &str, arg: &str) -> Result<Value> {
    let store = Store::open(Store::default_dir()?)?;
    if op == "pair" {
        ensure!(store.state()?.enabled, "off");
        ensure_running(&store)?;
    } else if op == "start" {
        let state = store.state()?;
        if state.enabled && !state.phones.is_empty() {
            ensure_running(&store)?;
        }
        return ctl("status", "");
    }
    if let Ok(answer) = ask(op, arg) {
        if op == "on" { return ctl("start", ""); }
        return Ok(answer);
    }
    // Nobody is running: the file is ours while the lock is.
    let lock = try_lock(&store)?.context("busy")?;
    let mut state = store.state()?;
    match op {
        "status" | "cancel" => {}
        "on" | "off" => {
            state.enabled = op == "on";
            store.save(&state)?;
            drop(lock);
            if op == "on" { return ctl("start", ""); }
        }
        "remove" => {
            let before = state.phones.len();
            state.phones.retain(|p| p.id.to_string() != arg);
            ensure!(state.phones.len() < before, "unknown_phone");
            store.save(&state)?;
        }
        _ => anyhow::bail!("not_running"),
    }
    Ok(json!({"ok": daemon::view(&state, |_| false)}))
}

#[tokio::main]
async fn serve() -> Result<()> {
    let store = Store::open(Store::default_dir()?)?;
    let _lock = try_lock(&store)?.context("already running")?;
    std::fs::write(store.path("build"), build()?)?;
    let runtime = runtime()?;
    let endpoint = daemon::bind(store.key()?, store.state()?.relay.as_deref()).await?;
    let socket = runtime.join("remote.sock");
    let control = daemon::control(&socket)?;
    daemon::Daemon::new(endpoint, store, runtime.join("host.sock"), std::env::current_exe()?.with_file_name("wyss-console"))?.run(control).await;
    let _ = std::fs::remove_file(socket);
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["serve"] => serve(),
        ["ctl", op, rest @ ..] if rest.len() < 2 => {
            let answer = ctl(op, rest.first().unwrap_or(&"")).unwrap_or_else(|e| json!({"err": {"code": e.to_string()}}));
            println!("{answer}");
            Ok(())
        }
        _ => anyhow::bail!("wyss-remote serve | ctl OP [ARG]"),
    }
}
