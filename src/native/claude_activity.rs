//! The Claude launch overlay and its local, allowlisted callback output.
use super::{prompt_queue::Turn, store, usage};
use nix::{
    fcntl::{Flock, FlockArg},
    libc,
    unistd::geteuid,
};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use nix::port::{
        fs::{MetadataExt, OpenOptionsExt},
    };
#[cfg(unix)]
use nix::port::process::CommandExt;
use std::{
    ffi::{OsStr, OsString},
    fs::{self, OpenOptions},
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

pub const LAUNCH: &str = "--claude-activity-launch";
pub const RECEIVE: &str = "--claude-activity-receive";
const MAX_INPUT: u64 = 256 * 1024;
const SETTINGS: [&str; 2] = ["settings.json", "settings.local.json"];

fn private(dir: &Path) -> bool {
    dir.is_absolute()
        && nix::port::fs::lmeta(dir)
            .is_ok_and(|m| m.is_dir() && m.uid() == geteuid().as_raw() && m.mode() & 0o777 == 0o700)
}

fn session_id(dir: &Path) -> Option<Uuid> {
    dir.file_name()?.to_str()?.parse().ok()
}

/// Holds the conversation Claude is on once `/clear` or `/resume` left the launch id behind.
const CURRENT: &str = "conversation";

fn current(dir: &Path) -> Option<Uuid> {
    match store::read_bounded(&dir.join(CURRENT), 64) {
        Some(bytes) => std::str::from_utf8(&bytes).ok()?.parse().ok(),
        None => session_id(dir),
    }
}

#[cfg(unix)]
/// One word for sh or fish. fish reads backslash escapes inside single quotes and sh does not,
/// so quotes and backslashes are written outside them.
fn word(text: &str) -> String {
    let mut out = String::from("'");
    for c in text.chars() {
        match c {
            '\'' => out.push_str(r"'\''"),
            '\\' => out.push_str(r"'\\'"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

#[cfg(unix)]
/// Reads the status input once, keeps our reading, then runs the owner's own status line on it.
/// The helper gets an empty environment; the owner's command keeps the one it always had.
fn chain(exe: &Path, dir: &Path, theirs: &str) -> Option<String> {
    let script = format!(
        r#"i=$(cat); printf %s "$i" | /usr/bin/env -i "$1" {RECEIVE} "$2" usage; printf %s "$i" | sh -c "$3""#
    );
    Some(format!(
        "/bin/sh -c {} wyss {} {} {}",
        word(&script),
        word(exe.to_str()?),
        word(dir.to_str()?),
        word(theirs)
    ))
}

/// The status line of Windows goes through Git Bash when it is there and PowerShell when it is not.
/// A plain word means the same to both; anything else needs PowerShell to unquote it.
#[cfg(windows)]
fn command(exe: &Path, dir: &Path, channel: &str) -> Option<String> {
    let slashes = |path: &Path| path.to_str().map(|p| p.replace('\\', "/"));
    let words = [slashes(exe)?, RECEIVE.to_owned(), slashes(dir)?, channel.to_owned()];
    let plain = |w: &String| w.bytes().all(|b| b.is_ascii_alphanumeric() || b"/:._-".contains(&b));
    if words.iter().all(plain) {
        return Some(words.join(" "));
    }
    if words.iter().any(|w| w.contains(['"', '$', '`', '%', '!'])) {
        return None;
    }
    let quoted = words.map(|w| format!("'{}'", w.replace('\'', "''"))).join(" ");
    Some(format!("powershell -NoProfile -Command \"& {quoted}\""))
}

/// The owner's own status line, as written in their settings: it never goes through our quoting.
#[cfg(windows)]
const THEIRS: &str = "status-line";

/// Keeps our reading, then runs the owner's own status line on the same input, in the shell Claude
/// chose for this one.
#[cfg(windows)]
pub fn status(args: &[OsString], stdin: impl Read, out: &mut impl io::Write) -> io::Result<()> {
    use nix::port::process::{program, quiet, running};
    let Some(dir) = args.first().map(Path::new).filter(|dir| private(dir)) else { return Ok(()) };
    let mut data = Vec::new();
    stdin.take(MAX_INPUT + 1).read_to_end(&mut data)?;
    receive(&[dir.into(), "usage".into()], &data[..]);
    let Some(theirs) = store::read_bounded(&dir.join(THEIRS), MAX_INPUT).and_then(|b| String::from_utf8(b).ok()) else { return Ok(()) };
    let all = running();
    let above = outer_shell(std::process::id(), |pid| all.get(&pid).map(|p| (p.parent, p.name.as_str())));
    let (shell, posix) = above.and_then(|(pid, posix)| Some((program(pid)?, posix)))
        .or_else(|| git_bash(std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH"), crate::project::git::program()).map(|bash| (bash, true)))
        .unwrap_or(("powershell.exe".into(), false));
    let mut line = Command::new(shell);
    if posix { line.arg("-c") } else { line.args(["-NoProfile", "-Command"]) };
    let mut child = quiet(line.arg(theirs)).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn()?;
    let mut input = child.stdin.take().expect("piped stdin");
    let writer = std::thread::spawn(move || { let _ = io::Write::write_all(&mut input, &data); });
    io::copy(&mut child.stdout.take().expect("piped stdout"), out)?;
    let _ = writer.join();
    child.wait().map(drop)
}

/// Where Claude finds Git Bash. A bash that starts one program may give it its place and leave no
/// trace above it: then the rule of Claude decides, Git Bash when it is there and PowerShell if not.
#[cfg(any(windows, test))]
fn git_bash(named: Option<OsString>, git: Option<PathBuf>) -> Option<PathBuf> {
    let beside = || Some(git?.parent()?.parent()?.join("bin").join("bash.exe"));
    named.map(PathBuf::from).filter(|p| p.is_file()).or_else(|| beside().filter(|p| p.is_file()))
}

/// The last shell going up from `pid` before a program that is not one, and whether it is a POSIX
/// shell. Ours may have put a PowerShell of its own in between.
#[cfg(any(windows, test))]
fn outer_shell<'a>(pid: u32, process: impl Fn(u32) -> Option<(u32, &'a str)>) -> Option<(u32, bool)> {
    let (mut at, mut found) = (process(pid)?.0, None);
    for _ in 0..8 {
        let Some((parent, name)) = process(at) else { break };
        let posix = match name.to_ascii_lowercase().trim_end_matches(".exe") {
            "bash" | "sh" => true,
            "powershell" | "pwsh" => false,
            _ => break,
        };
        found = Some((at, posix));
        at = parent;
    }
    found
}

/// A hook: on Windows its program is started directly, with no shell between.
#[cfg(windows)]
fn callback(exe: &Path, dir: &Path) -> Option<Value> {
    Some(json!({"type": "command", "command": exe.to_str()?, "args": [RECEIVE, dir.to_str()?, "events"], "timeout": 5}))
}
#[cfg(unix)]
fn callback(exe: &Path, dir: &Path) -> Option<Value> {
    Some(json!({"type": "command", "command": command(exe, dir, "events")?, "timeout": 2}))
}

#[cfg(unix)]
fn command(exe: &Path, dir: &Path, channel: &str) -> Option<String> {
    let quote = |arg: &OsStr| arg.to_str().map(word);
    Some(format!(
        "/usr/bin/env -i {} {RECEIVE} {} {}",
        quote(exe.as_os_str())?,
        quote(dir.as_os_str())?,
        quote(OsStr::new(channel))?
    ))
}

#[derive(Deserialize)]
struct StatusKey {
    #[serde(rename = "statusLine", default, deserialize_with = "present")]
    status: Option<Value>,
}

fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

/// The `statusLine` of one settings file: `Ok(None)` when it has none, `Err` when it cannot tell.
fn status_key(path: &Path) -> Result<Option<Value>, ()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        _ => {}
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(drop)?;
    let meta = nix::port::fs::fmeta(&file).map_err(drop)?;
    if !meta.is_file() || meta.uid() != geteuid().as_raw() || meta.len() > MAX_INPUT {
        return Err(());
    }
    // Only this top-level field is kept. Deserialization skips every other value, including
    // environment settings, and never retains or emits them.
    serde_json::from_reader::<_, StatusKey>(BufReader::new(file.take(MAX_INPUT + 1)))
        .map(|v| v.status)
        .map_err(drop)
}

enum Owner {
    /// No status line anywhere: ours is the only one.
    None,
    /// Their own, from their user settings: run after ours.
    Line(Value),
    /// One we must not take the place of or copy.
    Keep,
}

fn owner_status(config: &Path, project: &Path, home: Option<&Path>) -> Owner {
    // A project's settings may be someone else's text: its command is never copied. The owner's
    // own `~/.claude` is not a project's, and with another config dir (an Arsenal preset's own
    // home) Claude does not read it unless the project is the home folder itself.
    let own = home.filter(|h| *h != project).map(|h| h.join(".claude"));
    let elsewhere = project
        .ancestors()
        .map(|p| p.join(".claude"))
        .filter(|root| root != config && Some(root) != own.as_ref())
        .any(|root| {
            SETTINGS
                .iter()
                .any(|name| status_key(&root.join(name)) != Ok(None))
        });
    if elsewhere || status_key(&config.join("settings.local.json")) != Ok(None) {
        return Owner::Keep;
    }
    match status_key(&config.join("settings.json")) {
        Ok(None) => Owner::None,
        Ok(Some(line)) if line["type"] == "command" && line["command"].is_string() => {
            Owner::Line(line)
        }
        _ => Owner::Keep,
    }
}

fn compose(mut overlay: Value, status: Option<Value>, events: &Value) -> Option<Value> {
    let map = overlay.as_object_mut()?;
    if let Some(line) = status {
        map.entry("statusLine").or_insert(line);
    }
    let hooks = map
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()?;
    for (event, matcher) in [
        ("SessionStart", ""),
        ("UserPromptSubmit", ""),
        ("Stop", ""),
        ("StopFailure", ""),
        ("SessionEnd", ""),
        ("Interrupt", ""),
        ("PostToolUse", ""),
        ("PostToolUseFailure", ""),
        ("PostToolBatch", ""),
        ("PermissionRequest", ""),
        ("PreToolUse", "AskUserQuestion|ExitPlanMode"),
        ("Elicitation", ""),
        (
            "Notification",
            "idle_prompt|permission_prompt|elicitation_dialog|elicitation_url_dialog|agent_needs_input",
        ),
    ] {
        hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()?
            .push(json!({
                "matcher": matcher,
                "hooks": [events]
            }));
    }
    Some(overlay)
}

/// The host's own program, for the callbacks it hands to Claude.
pub(super) fn helper() -> Option<PathBuf> {
    on_disk(std::env::current_exe().ok()?)
}

/// Installing twice under a running host removes the file it started from, and Linux then reports
/// its path with ` (deleted)` at the end. The program installed at that path answers the same
/// callbacks, so it takes over once it passes the checks of any helper.
fn on_disk(exe: PathBuf) -> Option<PathBuf> {
    let Some(path) = exe.to_str().and_then(|path| path.strip_suffix(" (deleted)")) else {
        return Some(exe);
    };
    crate::screen::locate::verify(Path::new(path), geteuid().as_raw()).ok()?;
    Some(path.into())
}

#[cfg(unix)]
/// Runs after the shell's startup files so the status-line decision sees its effective config
/// directory. A failed overlay falls back to the original arguments and gives no dispatch signal.
pub fn launch(args: &[OsString]) -> io::Error {
    let [dir, program, original @ ..] = args else {
        return io::Error::new(
            io::ErrorKind::InvalidInput,
            "missing Claude launch arguments",
        );
    };
    let prepared = (|| {
        let exe = std::env::current_exe().ok()?;
        let cwd = std::env::current_dir().ok()?;
        let config = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude")))?;
        prepare(Path::new(dir), &exe, &config, &cwd, original)
    })();
    Command::new(program)
        .args(prepared.as_deref().unwrap_or(original))
        .exec()
}

/// The folder Claude reads its settings from when nobody chose another.
#[cfg(windows)]
pub(super) fn config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude")))
}

pub(super) fn prepare(
    dir: &Path,
    exe: &Path,
    config: &Path,
    cwd: &Path,
    original: &[OsString],
) -> Option<Vec<OsString>> {
    if !private(dir) {
        return None;
    }
    let session_id = session_id(dir)?;
    let _ = fs::remove_file(dir.join(CURRENT));
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let owned = owner_status(config, cwd, home.as_deref());
    let position = original.iter().position(|arg| arg == "--settings");
    let settings = if let Some(i) = position {
        let path = dir.join("settings.json");
        if original.get(i + 1)? != path.as_os_str() {
            return None;
        }
        serde_json::from_slice(&store::read_bounded(&path, MAX_INPUT)?).ok()?
    } else {
        json!({})
    };
    let status = match owned {
        Owner::Keep => None,
        Owner::None => Some(json!({ "type": "command", "command": command(exe, dir, "usage")? })),
        #[cfg(windows)]
        Owner::Line(mut line) => {
            store::write_atomic(&dir.join(THEIRS), line["command"].as_str()?.as_bytes()).ok()?;
            line["command"] = command(exe, dir, "status")?.into();
            Some(line)
        }
        #[cfg(unix)]
        Owner::Line(mut line) => {
            line["command"] = chain(exe, dir, line["command"].as_str()?)?.into();
            Some(line)
        }
    };
    let overlay = compose(settings, status, &callback(exe, dir)?)?;
    let bytes = serde_json::to_vec(&overlay).ok()?;
    let path = dir.join("activity-settings.json");
    store::write_atomic(&path, &bytes).ok()?;
    let mut words = original.to_vec();
    if let Some(i) = position {
        words[i + 1] = path.into_os_string();
    } else {
        words.splice(..0, ["--settings".into(), path.into_os_string()]);
    }
    words.splice(..0, ["--session-id".into(), session_id.to_string().into()]);
    Some(words)
}

#[derive(Deserialize)]
struct HookInput {
    session_id: String,
    hook_event_name: String,
    notification_type: Option<String>,
    tool_name: Option<String>,
    source: Option<String>,
    /// Set when the hook fired inside a subagent.
    agent_id: Option<String>,
}

/// The conversation the terminal just moved to.
/// ponytail: `fork` is ignored because `/fork` reports it for a background copy that must not take
/// the bar; `/branch` reports it too, so a branched conversation stays unread.
fn moved(raw: &[u8]) -> Option<Uuid> {
    let data: HookInput = serde_json::from_slice(raw).ok()?;
    (data.hook_event_name == "SessionStart"
        && matches!(data.source.as_deref(), Some("startup" | "resume" | "clear" | "compact")))
    .then(|| data.session_id.parse().ok())?
}

fn hook(raw: &[u8], id: Uuid) -> Option<String> {
    let data: HookInput = serde_json::from_slice(raw).ok()?;
    if data.session_id.parse::<Uuid>().ok()? != id {
        return None;
    }
    let name = data.hook_event_name.as_str();
    let event = if name == "Notification" {
        data.notification_type.as_deref()?
    } else {
        name
    };
    match event {
        "UserPromptSubmit"
        | "Stop"
        | "StopFailure"
        | "SessionEnd"
        | "Interrupt"
        | "PermissionRequest"
        | "Elicitation"
        | "idle_prompt"
        | "permission_prompt"
        | "elicitation_dialog"
        | "elicitation_url_dialog"
        | "agent_needs_input" => Some(event.to_owned()),
        // A rejected question or plan has no event of its own, only the end of its batch.
        "PostToolBatch" => data.agent_id.is_none().then(|| "answered".to_owned()),
        "PostToolUse" | "PostToolUseFailure" => Some(
            match data.tool_name.as_deref() {
                Some("AskUserQuestion" | "ExitPlanMode") => "answered",
                _ if data.agent_id.is_some() => "subagent_tool_done",
                _ => "tool_done",
            }
            .to_owned(),
        ),
        "PreToolUse"
            if matches!(
                data.tool_name.as_deref(),
                Some("AskUserQuestion" | "ExitPlanMode")
            ) =>
        {
            Some(event.to_owned())
        }
        _ => None,
    }
}

pub(super) fn turn(dir: &Path) -> Option<Turn> {
    store::read_bounded(&dir.join("turn.json"), 1024).and_then(|b| serde_json::from_slice(&b).ok())
}

fn write_turn(dir: &Path, event: &str) -> Option<()> {
    // These hooks can overlap. Serialize the read/modify/write without retaining the input JSON.
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("turn.lock"))
        .ok()?;
    if !nix::port::fs::fmeta(&file)
        .is_ok_and(|m| m.is_file() && m.uid() == geteuid().as_raw())
    {
        return None;
    }
    let _guard = Flock::lock(file, FlockArg::LockExclusive).ok()?;
    let event = if event == "Elicitation" {
        "elicitation_dialog"
    } else {
        event
    };
    let previous = turn(dir);
    let state = Turn::event(previous, event, store::now())?;
    if previous == Some(state) {
        return Some(());
    }
    store::write_atomic(&dir.join("turn.json"), &serde_json::to_vec(&state).ok()?).ok()
}

/// The provider supplies these JSON objects on stdin. Only recognized numeric readings or a
/// fixed lifecycle enum leave the helper. It produces no stdout and modifies no CLI file.
pub fn receive(args: &[OsString], stdin: impl Read) {
    let [dir, channel] = args else { return };
    let dir = Path::new(dir);
    if !private(dir) {
        return;
    }
    let Some(id) = current(dir) else { return };
    let mut data = Vec::new();
    if stdin.take(MAX_INPUT + 1).read_to_end(&mut data).is_err() || data.len() as u64 > MAX_INPUT {
        return;
    }
    match channel.to_str() {
        Some("usage") => {
            if let Some(reading) = usage::claude_reading(&data, id, store::now())
                && let Ok(bytes) = serde_json::to_vec(&reading)
            {
                let _ = store::write_atomic(&dir.join("usage.json"), &bytes);
            }
        }
        Some("events") => {
            if let Some(next) = moved(&data) {
                if next != id
                    && store::write_atomic(&dir.join(CURRENT), next.to_string().as_bytes()).is_ok()
                    && let Ok(bytes) = serde_json::to_vec(&usage::Reading::default())
                {
                    // The old conversation's context is not this one's.
                    let _ = store::write_atomic(&dir.join("usage.json"), &bytes);
                }
            } else if let Some(event) = hook(&data, id) {
                write_turn(dir, &event);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_bash_is_the_one_named_or_the_one_beside_git() {
        let root = std::env::temp_dir().join(format!("wyss-bash-{}", Uuid::new_v4()));
        for dir in ["cmd", "bin"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let (git, bash, named) = (root.join("cmd").join("git.exe"), root.join("bin").join("bash.exe"), root.join("named.exe"));
        assert_eq!(git_bash(None, Some(git.clone())), None);
        std::fs::write(&bash, b"").unwrap();
        assert_eq!(git_bash(Some(named.clone().into()), Some(git.clone())), Some(bash));
        std::fs::write(&named, b"").unwrap();
        assert_eq!(git_bash(Some(named.clone().into()), Some(git)), Some(named));
        assert_eq!(git_bash(None, None), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_shell_of_a_status_line_is_the_outermost_one() {
        let all = [(9, (8, "wyss-host.exe")), (8, (7, "powershell.exe")), (7, (6, "bash.exe")), (6, (5, "claude.exe")), (5, (1, "pwsh.exe")),
            (19, (18, "wyss-host.exe")), (18, (6, "PowerShell.EXE")), (29, (6, "wyss-host.exe"))];
        let find = |pid: u32| all.iter().find(|p| p.0 == pid).map(|p| p.1);
        assert_eq!(outer_shell(9, find), Some((7, true)));
        assert_eq!(outer_shell(19, find), Some((18, false)));
        assert_eq!(outer_shell(29, find), None);
    }

    #[test]
    #[cfg_attr(windows, ignore = "a fixture of Linux: a shell script, a POSIX path or permission bits")]
    fn a_host_whose_program_was_replaced_uses_the_installed_one() {
        let root = Path::new("/dev/shm").join(format!("wyss-replaced-{}", Uuid::new_v4().simple()));
        std::fs::create_dir(&root).unwrap();
        nix::port::fs::set_mode(&root, 0o700).unwrap();
        let exe = root.join("wyss-host");
        let install = |mode| {
            std::fs::copy("/usr/bin/sleep", &exe).unwrap();
            nix::port::fs::set_mode(&exe, mode).unwrap();
        };
        install(0o755);
        let mut child = Command::new(&exe).arg("60").spawn().unwrap();
        let seen = || std::fs::read_link(format!("/proc/{}/exe", child.id())).unwrap();
        // `spawn` may return a moment before the system names the new program.
        for _ in 0..200 {
            if seen() == exe { break }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(on_disk(seen()), Some(exe.clone()));
        std::fs::remove_file(&exe).unwrap();
        let deleted = seen();
        let gone = on_disk(deleted.clone());
        install(0o755);
        let replaced = on_disk(deleted.clone());
        nix::port::fs::set_mode(&exe, 0o777).unwrap();
        let unsafe_file = on_disk(deleted.clone());
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(deleted.to_str().unwrap().ends_with("wyss-host (deleted)"), "{deleted:?}");
        assert_eq!(gone, None, "nothing installed there");
        assert_eq!(replaced, Some(exe));
        assert_eq!(unsafe_file, None, "writable by others");
    }

    fn launch_overlay(user: &str, project_settings: Option<&str>) -> (Value, PathBuf) {
        // Not the temp folder: it may sit under the home of whoever runs this, whose own
        // `.claude` would then count as a project's.
        let root = Path::new("/dev/shm").join(format!("wyss-line-{}", Uuid::new_v4().simple()));
        let (config, project) = (root.join("config"), root.join("project"));
        let dir = root.join(Uuid::new_v4().simple().to_string());
        for folder in [&config, &project.join(".claude"), &dir] {
            std::fs::create_dir_all(folder).unwrap();
        }
        nix::port::fs::set_mode(&dir, 0o700).unwrap();
        std::fs::write(config.join("settings.json"), user).unwrap();
        if let Some(text) = project_settings {
            std::fs::write(project.join(".claude/settings.json"), text).unwrap();
        }
        // The stand-in for the helper keeps what it was given on stdin.
        let exe = root.join("it's \\ helper");
        std::fs::write(&exe, "#!/bin/sh\ncat > \"$0.got\"\n").unwrap();
        nix::port::fs::set_mode(&exe, 0o700).unwrap();
        prepare(&dir, &exe, &config, &project, &[]).unwrap();
        let bytes = std::fs::read(dir.join("activity-settings.json")).unwrap();
        (serde_json::from_slice(&bytes).unwrap(), root)
    }

    #[test]
    #[cfg_attr(windows, ignore = "a fixture of Linux: a shell script, a POSIX path or permission bits")]
    fn the_owners_status_line_still_shows_and_the_reading_arrives() {
        let user = r#"{"statusLine":{"type":"command","command":"printf 'BADGE '; cat","padding":1}}"#;
        let (overlay, root) = launch_overlay(user, None);
        assert_eq!(overlay["statusLine"]["padding"], 1);
        assert!(overlay["hooks"]["SessionStart"].is_array());
        let line = overlay["statusLine"]["command"].as_str().expect("a status line");
        let input = root.join("input");
        std::fs::write(&input, "{\"a\": \"b\\\\c\"}").unwrap();
        let sent = std::fs::read_to_string(&input).unwrap();
        for shell in ["sh", "bash", "fish"] {
            let mut command = std::process::Command::new(shell);
            if shell == "fish" {
                command.arg("--no-config");
            }
            // fish or bash may not be installed where this runs; sh always is.
            let Ok(out) = command
                .args(["-c", line])
                .stdin(std::fs::File::open(&input).unwrap())
                .output()
            else {
                continue;
            };
            assert_eq!(String::from_utf8_lossy(&out.stdout), format!("BADGE {sent}"), "{shell}");
            assert_eq!(std::fs::read_to_string(root.join("it's \\ helper.got")).unwrap(), sent, "{shell}");
            std::fs::remove_file(root.join("it's \\ helper.got")).unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    /// An Arsenal preset runs with a config dir of its own: the owner's `~/.claude` is not read.
    #[test]
    fn a_preset_home_gets_the_reading_even_when_the_owner_has_a_status_line() {
        let root = Path::new("/dev/shm").join(format!("wyss-preset-{}", Uuid::new_v4().simple()));
        let (home, preset, project) = (root.join("home"), root.join("preset"), root.join("home/work/app"));
        for folder in [home.join(".claude"), preset.clone(), project.join(".claude")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let line = r#"{"statusLine":{"type":"command","command":"mine"}}"#;
        std::fs::write(home.join(".claude/settings.json"), line).unwrap();
        assert!(matches!(owner_status(&preset, &project, Some(&home)), Owner::None));
        // Without knowing the home it stays out of the way, and a project's own line still wins.
        assert!(matches!(owner_status(&preset, &project, None), Owner::Keep));
        std::fs::write(project.join(".claude/settings.json"), line).unwrap();
        assert!(matches!(owner_status(&preset, &project, Some(&home)), Owner::Keep));
        // The home folder as the project is read by Claude whatever the config dir.
        assert!(matches!(owner_status(&preset, &home, Some(&home)), Owner::Keep));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg_attr(windows, ignore = "a fixture of Linux: a shell script, a POSIX path or permission bits")]
    fn a_projects_status_line_is_never_copied() {
        let user = r#"{"statusLine":{"type":"command","command":"mine"}}"#;
        let project = r#"{"statusLine":{"type":"command","command":"theirs"}}"#;
        let (overlay, root) = launch_overlay(user, Some(project));
        assert!(overlay.get("statusLine").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn existing_status_and_hooks_survive() {
        let previous = json!({"statusLine":{"type":"command","command":"original"},
            "hooks":{"Stop":[{"matcher":"","hooks":[{"type":"command","command":"original stop"}]}]}});
        let ours = json!({"type":"command","command":"wyss"});
        let next = compose(previous.clone(), Some(ours), &json!({"type": "command", "command": "monitor", "timeout": 2})).unwrap();
        assert_eq!(next["statusLine"], previous["statusLine"]);
        assert_eq!(next["hooks"]["Stop"][0], previous["hooks"]["Stop"][0]);
        assert_eq!(next["hooks"]["Stop"][1]["hooks"][0]["command"], "monitor");
        assert!(compose(json!({"hooks":{"Stop":"unknown"}}), None, &json!({})).is_none());
    }

    #[test]
    fn lifecycle_checks_session_and_known_events() {
        let id = Uuid::new_v4();
        let raw = json!({"session_id":id.to_string(),"hook_event_name":"Notification","notification_type":"idle_prompt"});
        assert_eq!(
            hook(raw.to_string().as_bytes(), id).as_deref(),
            Some("idle_prompt")
        );
        assert!(hook(raw.to_string().as_bytes(), Uuid::new_v4()).is_none());
        assert!(hook(b"{", id).is_none());
        assert!(
            hook(
                json!({"session_id":id.to_string(),"hook_event_name":"NewEvent"})
                    .to_string()
                    .as_bytes(),
                id
            )
            .is_none()
        );
    }

    #[test]
    fn a_finished_tool_says_whose_it_was() {
        let id = Uuid::new_v4();
        let done = |tool: &str, agent: Option<&str>| {
            let raw = json!({"session_id":id.to_string(),"hook_event_name":"PostToolUse","tool_name":tool,"agent_id":agent});
            hook(raw.to_string().as_bytes(), id)
        };
        assert_eq!(done("AskUserQuestion", None).as_deref(), Some("answered"));
        assert_eq!(done("Bash", None).as_deref(), Some("tool_done"));
        assert_eq!(done("Bash", Some("a1")).as_deref(), Some("subagent_tool_done"));
        let batch = |agent: Option<&str>| {
            let raw = json!({"session_id":id.to_string(),"hook_event_name":"PostToolBatch","agent_id":agent});
            hook(raw.to_string().as_bytes(), id)
        };
        assert_eq!(batch(None).as_deref(), Some("answered"), "a rejected question ends with its batch");
        assert_eq!(batch(Some("a1")), None);
    }

    #[test]
    #[cfg_attr(windows, ignore = "a fixture of Linux: a shell script, a POSIX path or permission bits")]
    fn a_cleared_or_resumed_conversation_is_still_read() {
        let root = Path::new("/dev/shm").join(format!("wyss-clear-{}", Uuid::new_v4().simple()));
        let launched = Uuid::new_v4();
        let dir = root.join(launched.simple().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        nix::port::fs::set_mode(&dir, 0o700).unwrap();
        let send = |channel: &str, data: Value| {
            receive(&[dir.clone().into(), channel.into()], data.to_string().as_bytes())
        };
        let start = |id: Uuid, source: &str| json!({"session_id":id.to_string(),"hook_event_name":"SessionStart","source":source});
        let used = |id: Uuid, percent: u8| json!({"session_id":id.to_string(),"context_window":{"used_percentage":percent}});
        let context = || {
            let bytes = std::fs::read(dir.join("usage.json")).unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()["context"].as_f64()
        };
        send("usage", used(launched, 40));
        assert_eq!(context(), Some(40.0));
        for source in ["startup", "clear", "resume"] {
            let next = Uuid::new_v4();
            send("events", start(next, source));
            assert_eq!(context(), None, "{source}: the old conversation's context is gone");
            send("usage", used(next, 7));
            assert_eq!(context(), Some(7.0), "{source}");
            send("events", json!({"session_id":next.to_string(),"hook_event_name":"UserPromptSubmit"}));
            assert!(turn(&dir).is_some(), "{source}");
            // A background fork does not take the bar.
            send("events", start(Uuid::new_v4(), "fork"));
            send("usage", used(next, 9));
            assert_eq!(context(), Some(9.0), "{source}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
