//! What a phone sends to the computer: photos for the agents and voice to turn into text.
use crate::store::private_dir;
use nix::port::{fs::OpenOptionsExt, process::quiet};
use serde_json::Value;
use std::{
    fs, io::{ErrorKind, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

/// A photo arrives already reduced; five minutes of voice weigh about one megabyte.
const MAX_FILE: u64 = 8 * 1024 * 1024;
/// An agent may read a photo again while its conversation goes on.
const KEEP: Duration = Duration::from_secs(7 * 24 * 3600);
/// A voice goes as it is heard: this is for one the phone left half sent.
const LEFT: Duration = Duration::from_secs(3600);
const VOICE: Duration = Duration::from_secs(150);

/// Only a name made here: what a phone says is never a path.
fn file(dir: &Path, kind: &str, id: &str) -> Option<PathBuf> {
    let extension = match kind { "photo" => "jpg", "voice" => "webm", _ => return None };
    (id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| dir.join(format!("{id}.{extension}")))
}

/// Adds one piece. The first has no name and gets one; the next continue exactly where the file ends,
/// so a piece that was lost or came twice is refused instead of spoiling it.
pub fn add(dir: &Path, kind: &str, id: Option<&str>, from: u64, data: &[u8]) -> Result<(String, PathBuf), &'static str> {
    let id = match id {
        Some(id) => id.to_owned(),
        None => {
            private_dir(dir).map_err(|_| "not_saved")?;
            clean(dir);
            let mut name = [0; 8];
            getrandom::fill(&mut name).map_err(|_| "not_saved")?;
            crate::hex(&name)
        }
    };
    let path = file(dir, kind, &id).ok_or("bad_request")?;
    if data.is_empty() {
        return Err("bad_request");
    }
    if from.saturating_add(data.len() as u64) > MAX_FILE {
        let _ = fs::remove_file(&path);
        return Err("too_big");
    }
    let mut options = fs::OpenOptions::new();
    options.append(true).create_new(from == 0).mode(0o600);
    let mut out = options.open(&path).map_err(|e| if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::AlreadyExists) { "bad_request" } else { "not_saved" })?;
    if out.metadata().map_err(|_| "not_saved")?.len() != from {
        return Err("bad_request");
    }
    out.write_all(data).map_err(|_| "not_saved")?;
    Ok((id, path))
}

fn clean(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let keep = if entry.path().extension().is_some_and(|e| e == "jpg") { KEEP } else { LEFT };
        if entry.metadata().and_then(|m| m.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|age| age > keep)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Deletes the voice whatever happens, also when the phone goes away half way.
struct Gone(PathBuf);
impl Drop for Gone {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

const HANDY: &str = "com.pais.handy";

/// Handy with the owner's model and language but without their word list: given one, Whisper leaves
/// out whole stretches of a long voice or makes them up. Theirs stays as it is; this is a copy.
/// Nothing when there is no list, or its settings are not where Linux keeps them.
#[cfg(unix)]
fn plain_handy(dir: &Path, data: &Path) -> Option<PathBuf> {
    fn clear(value: &mut Value) -> bool {
        match value {
            Value::Object(all) => all.iter_mut().fold(false, |found, (name, value)| {
                let list = name == "custom_words" && value.as_array().is_some_and(|words| !words.is_empty());
                if list { *value = Value::Array(Vec::new()) }
                found | list | clear(value)
            }),
            _ => false,
        }
    }
    let own = data.join(HANDY);
    let mut settings: Value = serde_json::from_slice(&fs::read(own.join("settings_store.json")).ok()?).ok()?;
    if !clear(&mut settings) {
        return None;
    }
    let home = dir.join("handy");
    let copy = home.join(HANDY);
    private_dir(&home).ok()?;
    private_dir(&copy).ok()?;
    let models = copy.join("models");
    let _ = fs::remove_file(&models);
    std::os::unix::fs::symlink(own.join("models"), models).ok()?;
    let store = copy.join("settings_store.json");
    let _ = fs::remove_file(&store);
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(store).ok()?.write_all(settings.to_string().as_bytes()).ok()?;
    Some(home)
}
#[cfg(not(unix))]
fn plain_handy(_: &Path, _: &Path) -> Option<PathBuf> {
    None
}

/// Where the programs of this user keep their data.
fn data() -> PathBuf {
    let absolute = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    absolute("XDG_DATA_HOME").unwrap_or_else(|| absolute("HOME").unwrap_or_default().join(".local/share"))
}

async fn run(program: &str, args: &[&std::ffi::OsStr], home: Option<PathBuf>, missing: &'static str) -> Result<Vec<u8>, &'static str> {
    let mut command = tokio::process::Command::new(program);
    quiet(command.as_std_mut());
    if let Some(home) = home {
        command.env("XDG_DATA_HOME", home);
    }
    let out = command.args(args).current_dir("/").stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).output().await;
    match out {
        Ok(out) if out.status.success() => Ok(out.stdout),
        Ok(_) => Err("voice_failed"),
        Err(e) if e.kind() == ErrorKind::NotFound => Err(missing),
        Err(_) => Err("voice_failed"),
    }
}

/// The words of a voice sent before, by the speech program of this computer: it does not leave it.
pub async fn words(dir: &Path, id: &str, ffmpeg: &str, handy: &str) -> Result<String, &'static str> {
    let voice = Gone(file(dir, "voice", id).filter(|p| p.is_file()).ok_or("bad_request")?);
    let wav = Gone(voice.0.with_extension("wav"));
    let work = async {
        let o = std::ffi::OsStr::new;
        // The format is fixed and it can only open files: what arrives cannot make it read anything else.
        run(ffmpeg, &[o("-v"), o("error"), o("-y"), o("-protocol_whitelist"), o("file"), o("-f"), o("matroska"), o("-i"), voice.0.as_os_str(),
            o("-vn"), o("-ac"), o("1"), o("-ar"), o("16000"), o("-c:a"), o("pcm_s16le"), o("-f"), o("wav"), wav.0.as_os_str()], None, "no_ffmpeg").await?;
        let out = run(handy, &[o("--transcribe-file"), wav.0.as_os_str(), o("--json")], plain_handy(dir, &data()), "no_handy").await?;
        let said: Value = serde_json::from_slice(&out).map_err(|_| "voice_failed")?;
        Ok(said["text"].as_str().ok_or("voice_failed")?.trim().to_owned())
    };
    tokio::time::timeout(VOICE, work).await.unwrap_or(Err("voice_failed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let mut name = [0; 8];
        getrandom::fill(&mut name).unwrap();
        std::env::var_os("WYSS_TEST_SCRATCH").map_or_else(std::env::temp_dir, PathBuf::from).join(format!("in-{}", crate::hex(&name)))
    }

    #[test]
    fn pieces_join_in_order_and_nothing_else_is_written() {
        let dir = dir();
        let (id, path) = add(&dir, "photo", None, 0, b"ab").unwrap();
        assert_eq!(add(&dir, "photo", Some(&id), 2, b"cd").unwrap().1, path);
        // Repeated, with a gap, from the start again, of another kind or with a name of its own.
        for (kind, id, from) in [("photo", &*id, 2), ("photo", &id, 9), ("photo", &id, 0), ("voice", &id, 4), ("exe", &id, 4), ("photo", "../../../../x", 4), ("photo", "0123456789ABCDEF", 4)] {
            assert_eq!(add(&dir, kind, Some(id), from, b"x").unwrap_err(), "bad_request", "{kind} {id} {from}");
        }
        assert_eq!(fs::read(&path).unwrap(), b"abcd");
        assert_eq!(add(&dir, "photo", Some(&id), MAX_FILE, b"x").unwrap_err(), "too_big");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "one that is too big does not stay");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_ones_go_when_another_arrives() {
        let dir = dir();
        let (_, old) = add(&dir, "photo", None, 0, b"x").unwrap();
        let (_, recent) = add(&dir, "photo", None, 0, b"x").unwrap();
        let (_, voice) = add(&dir, "voice", None, 0, b"x").unwrap();
        for (path, age) in [(&old, KEEP * 2), (&recent, LEFT * 2), (&voice, LEFT * 2)] {
            fs::File::options().write(true).open(path).unwrap().set_modified(std::time::SystemTime::now() - age).unwrap();
        }
        add(&dir, "photo", None, 0, b"x").unwrap();
        assert!(!old.exists() && recent.exists() && !voice.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn handy_runs_without_the_word_list_and_the_owners_stays() {
        let dir = dir();
        let own = dir.join("data").join(HANDY);
        fs::create_dir_all(own.join("models")).unwrap();
        fs::write(own.join("models/m.gguf"), "m").unwrap();
        let with = r#"{"settings":{"custom_words":["Wyss"],"selected_language":"es"}}"#;
        fs::write(own.join("settings_store.json"), with).unwrap();
        // Twice: the second finds what the first left.
        for _ in 0..2 {
            let copy = plain_handy(&dir, &dir.join("data")).unwrap().join(HANDY);
            let settings: Value = serde_json::from_slice(&fs::read(copy.join("settings_store.json")).unwrap()).unwrap();
            assert_eq!(settings, serde_json::json!({"settings": {"custom_words": [], "selected_language": "es"}}));
            assert!(copy.join("models/m.gguf").is_file());
        }
        assert_eq!(fs::read_to_string(own.join("settings_store.json")).unwrap(), with);
        fs::write(own.join("settings_store.json"), r#"{"settings":{"custom_words":[]}}"#).unwrap();
        assert!(plain_handy(&dir, &dir.join("data")).is_none() && plain_handy(&dir, &dir.join("no")).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    /// With the real programs and a voice of one's own: `WYSS_VOICE=voice.webm cargo test real_voice -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn real_voice() {
        let dir = dir();
        let (id, _) = add(&dir, "voice", None, 0, &fs::read(std::env::var("WYSS_VOICE").unwrap()).unwrap()).unwrap();
        println!("{} palabras", words(&dir, &id, "ffmpeg", "handy").await.unwrap().split_whitespace().count());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)] // its programs are shell scripts
    #[tokio::test]
    async fn a_voice_becomes_words_and_is_never_kept() {
        use std::os::unix::fs::PermissionsExt;
        let dir = dir();
        let script = |name: &str, text: &str| {
            private_dir(&dir).unwrap();
            let path = dir.join(name);
            fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            path.to_str().unwrap().to_owned()
        };
        // Copies its input to its output, and says what it was given.
        let ffmpeg = script("ffmpeg", r#"while [ "$1" != -i ]; do shift; done; in=$2; for out; do :; done; cp "$in" "$out""#);
        let handy = script("handy", r#"printf '{"text":" %s "}' "$(cat "$2")""#);
        let broken = script("broken", "exit 1");
        for (ffmpeg, handy, expected) in [
            (&*ffmpeg, &*handy, Ok("hola".to_owned())), (&broken, &handy, Err("voice_failed")), (&ffmpeg, &broken, Err("voice_failed")),
            ("/no/ffmpeg", &handy, Err("no_ffmpeg")), (&ffmpeg, "/no/handy", Err("no_handy")),
        ] {
            let (id, voice) = add(&dir, "voice", None, 0, b"hola").unwrap();
            assert_eq!(words(&dir, &id, ffmpeg, handy).await, expected);
            assert!(!voice.exists() && !voice.with_extension("wav").exists());
            assert_eq!(words(&dir, &id, ffmpeg, handy).await, Err("bad_request"), "it serves once");
        }
        assert_eq!(words(&dir, "../ffmpeg", &ffmpeg, &handy).await, Err("bad_request"));
        fs::remove_dir_all(dir).unwrap();
    }
}
