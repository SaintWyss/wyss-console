//! What a phone sends to the computer: photos and files for the agents, and voice to turn into text.
use crate::store::private_dir;
use nix::port::{fs::OpenOptionsExt, process::quiet};
use serde_json::Value;
use std::{
    fs, io::{ErrorKind, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

/// The phone keeps to the same number: see `BIGGEST` in Main.java. Five minutes of voice weigh ten megabytes.
const MAX_FILE: u64 = 20 * 1024 * 1024;
/// An agent may read a photo or a file again while its conversation goes on.
const KEEP: Duration = Duration::from_secs(7 * 24 * 3600);
/// A voice goes as it is heard: this is for one the phone left half sent.
const LEFT: Duration = Duration::from_secs(3600);
const VOICE: Duration = Duration::from_secs(150);

/// What is left of the name of a file: no separators, spaces, signs of a shell nor of Windows. The
/// end stays, which is what says the kind of file.
fn safe_name(name: &str) -> String {
    let clean: Vec<char> = name.chars().map(|c| if c.is_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    let end: String = clean[clean.len().saturating_sub(50)..].iter().collect();
    let end = end.trim_matches('.');
    if end.is_empty() { "archivo".to_owned() } else { end.to_owned() }
}

/// Only a name that begins with the one made here: what a phone says is never a path.
fn file(dir: &Path, kind: &str, id: &str) -> Option<PathBuf> {
    let (own, rest) = id.split_at_checked(16)?;
    let name = match kind {
        "photo" if rest.is_empty() => format!("{own}.jpg"),
        "voice" if rest.is_empty() => format!("{own}.wav"),
        "file" if rest.strip_prefix('-').is_some_and(|name| safe_name(name) == name) => id.to_owned(),
        _ => return None,
    };
    own.bytes().all(|b| b.is_ascii_hexdigit()).then(|| dir.join(name))
}

/// Adds one piece. The first has no id and gets one, which carries the `name` of a file; the next continue exactly where the file ends,
/// so a piece that was lost or came twice is refused instead of spoiling it.
pub fn add(dir: &Path, kind: &str, id: Option<&str>, name: &str, from: u64, data: &[u8]) -> Result<(String, PathBuf), &'static str> {
    let id = match id {
        Some(id) => id.to_owned(),
        None => {
            private_dir(dir).map_err(|_| "not_saved")?;
            clean(dir);
            let mut own = [0; 8];
            getrandom::fill(&mut own).map_err(|_| "not_saved")?;
            let own = crate::hex(&own);
            if kind == "file" { format!("{own}-{}", safe_name(name)) } else { own }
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
        let name = entry.file_name();
        // A voice is the only one named with nothing but its id and this ending.
        let keep = if name.len() == 20 && name.to_string_lossy().ends_with(".wav") { LEFT } else { KEEP };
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

#[cfg(unix)]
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

/// The speech program. On Windows its installer does not put it in PATH.
pub fn handy() -> PathBuf {
    #[cfg(windows)]
    for base in ["LOCALAPPDATA", "ProgramFiles"] {
        if let Some(path) = std::env::var_os(base).map(|base| PathBuf::from(base).join("Handy").join("handy.exe")).filter(|p| p.is_file()) {
            return path;
        }
    }
    PathBuf::from("handy")
}

/// The words of a voice sent before, by the speech program of this computer: it does not leave it.
pub async fn words(dir: &Path, id: &str, handy: &Path) -> Result<String, &'static str> {
    let voice = Gone(file(dir, "voice", id).filter(|p| p.is_file()).ok_or("bad_request")?);
    let mut command = tokio::process::Command::new(handy);
    quiet(command.as_std_mut());
    if let Some(home) = plain_handy(dir, &data()) {
        command.env("XDG_DATA_HOME", home);
    }
    command.arg("--transcribe-file").arg(&voice.0).arg("--json").current_dir(dir).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    let work = async {
        let out = command.output().await.map_err(|e| if e.kind() == ErrorKind::NotFound { "no_handy" } else { "voice_failed" })?;
        if !out.status.success() {
            return Err("voice_failed");
        }
        let said: Value = serde_json::from_slice(&out.stdout).map_err(|_| "voice_failed")?;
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
        let (id, path) = add(&dir, "photo", None, "", 0, b"ab").unwrap();
        assert_eq!(add(&dir, "photo", Some(&id), "", 2, b"cd").unwrap().1, path);
        // Repeated, with a gap, from the start again, of another kind or with a name of its own.
        for (kind, id, from) in [("photo", &*id, 2), ("photo", &id, 9), ("photo", &id, 0), ("voice", &id, 4), ("exe", &id, 4), ("photo", "../../../../x", 4), ("photo", "0123456789ABCDEF", 4)] {
            assert_eq!(add(&dir, kind, Some(id), "", from, b"x").unwrap_err(), "bad_request", "{kind} {id} {from}");
        }
        assert_eq!(fs::read(&path).unwrap(), b"abcd");
        assert_eq!(add(&dir, "photo", Some(&id), "", MAX_FILE, b"x").unwrap_err(), "too_big");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "one that is too big does not stay");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_keeps_its_name_without_what_could_make_it_a_path_or_an_order() {
        let dir = dir();
        for (name, kept) in [
            ("Lista de precios (1).xlsx", "Lista_de_precios__1_.xlsx"), ("../../.bashrc", "_.._.bashrc"), ("C:\\x\\año.pdf", "C__x_año.pdf"),
            ("a\n$(rm);\"'.sh", "a___rm____.sh"), ("", "archivo"), ("...", "archivo"), (&format!("{}.pdf", "ñ".repeat(300)), &format!("{}.pdf", "ñ".repeat(46))),
        ] {
            let (id, path) = add(&dir, "file", None, name, 0, b"ab").unwrap();
            assert_eq!(path.parent().unwrap(), dir);
            assert_eq!(path.file_name().unwrap().to_str().unwrap()[17..], *kept, "{name}");
            add(&dir, "file", Some(&id), "", 2, b"cd").unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"abcd");
        }
        for id in ["0123456789ABCDEF", "0123456789ABCDEF-", "0123456789ABCDEF-../x", "0123456789ABCDEF-a/b", "0123456789ABCDE/-a", "ñññññññññ-a"] {
            assert_eq!(add(&dir, "file", Some(id), "", 0, b"x").unwrap_err(), "bad_request", "{id}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_ones_go_when_another_arrives() {
        let dir = dir();
        let (_, old) = add(&dir, "photo", None, "", 0, b"x").unwrap();
        let (_, recent) = add(&dir, "photo", None, "", 0, b"x").unwrap();
        let (_, voice) = add(&dir, "voice", None, "", 0, b"x").unwrap();
        let (_, song) = add(&dir, "file", None, "a.wav", 0, b"x").unwrap();
        for (path, age) in [(&old, KEEP * 2), (&recent, LEFT * 2), (&voice, LEFT * 2), (&song, LEFT * 2)] {
            fs::File::options().write(true).open(path).unwrap().set_modified(std::time::SystemTime::now() - age).unwrap();
        }
        add(&dir, "photo", None, "", 0, b"x").unwrap();
        assert!(!old.exists() && recent.exists() && song.exists() && !voice.exists());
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

    /// With the real program and a voice of one's own: `WYSS_VOICE=voice.wav cargo test real_voice -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn real_voice() {
        let dir = dir();
        let (id, _) = add(&dir, "voice", None, "", 0, &fs::read(std::env::var("WYSS_VOICE").unwrap()).unwrap()).unwrap();
        println!("{} palabras", words(&dir, &id, &handy()).await.unwrap().split_whitespace().count());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)] // its program is a shell script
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
        let good = script("handy", r#"printf '{"text":" %s "}' "$(cat "$2")""#);
        let broken = script("broken", "exit 1");
        for (handy, expected) in [(&*good, Ok("hola".to_owned())), (&broken, Err("voice_failed")), ("/no/handy", Err("no_handy"))] {
            let handy = Path::new(handy);
            let (id, voice) = add(&dir, "voice", None, "", 0, b"hola").unwrap();
            assert_eq!(words(&dir, &id, handy).await, expected);
            assert!(!voice.exists());
            assert_eq!(words(&dir, &id, handy).await, Err("bad_request"), "it serves once");
        }
        assert_eq!(words(&dir, "../handy", Path::new(&good)).await, Err("bad_request"));
        fs::remove_dir_all(dir).unwrap();
    }
}
