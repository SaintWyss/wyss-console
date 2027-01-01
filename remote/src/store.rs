//! What this computer remembers: its key, whether access is on, and the linked phones.
use anyhow::{Context, Result, ensure};
use iroh::{EndpointId, SecretKey};
#[cfg(unix)]
use nix::port::fs::MetadataExt;
use nix::port::fs::{DirBuilderExt, OpenOptionsExt, lmeta, replace, set_file_mode};
use serde::{Deserialize, Serialize};
use std::{
    fs, io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const MAX_PHONES: usize = 8;
const LOG_LIMIT: u64 = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Phone {
    pub id: EndpointId,
    pub name: String,
    pub added_at: u64,
    #[serde(default)]
    pub seen_at: u64,
    /// The phone's second key, which can only wait for news of the agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watcher: Option<EndpointId>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub enabled: bool,
    #[serde(default)]
    pub phones: Vec<Phone>,
    /// Another iroh relay than the public ones. The phone learns it from the computer's address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
}

#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn me() -> u32 {
    nix::unistd::geteuid().as_raw()
}

/// Makes `dir` if it is missing; refuses one that others can enter or that is a link.
pub fn private_dir(dir: &Path) -> Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    // There a folder is born with the access of the one above, whatever `mode` says.
    #[cfg(windows)]
    if lmeta(dir).is_ok_and(|m| m.is_dir() && m.uid() == me()) {
        nix::port::fs::set_mode(dir, 0o700)?;
    }
    let meta = lmeta(dir)?;
    ensure!(meta.is_dir() && meta.uid() == me() && meta.mode() & 0o077 == 0, "unsafe directory {}", dir.display());
    Ok(())
}

impl Store {
    pub fn open(dir: PathBuf) -> Result<Self> {
        private_dir(&dir)?;
        Ok(Self { dir })
    }

    pub fn default_dir() -> Result<PathBuf> {
        let absolute = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
        Ok(absolute("XDG_STATE_HOME")
            .or_else(|| absolute("HOME").map(|h| h.join(".local/state")))
            .context("no HOME")?
            .join("wyss-console/remote"))
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let temp = self.path(&format!(".{name}.{}", std::process::id()));
        let _ = fs::remove_file(&temp);
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        replace(&temp, self.path(name))?;
        // Windows journals the rename itself.
        #[cfg(unix)]
        fs::File::open(&self.dir)?.sync_all()?;
        Ok(())
    }

    fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        match lmeta(self.path(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
            Ok(m) => ensure!(m.is_file() && m.uid() == me() && m.mode() & 0o077 == 0 && m.len() < 1 << 20, "unsafe file {name}"),
        }
        Ok(Some(fs::read(self.path(name))?))
    }

    /// A damaged file is an error, never an empty list: nobody gets in and nothing is overwritten.
    pub fn state(&self) -> Result<State> {
        let state: State = match self.read("state.json")? {
            Some(bytes) => serde_json::from_slice(&bytes).context("state.json")?,
            None => State::default(),
        };
        ensure!(state.phones.len() <= MAX_PHONES, "too many phones");
        Ok(state)
    }

    pub fn save(&self, state: &State) -> Result<()> {
        self.write("state.json", &serde_json::to_vec_pretty(state)?)
    }

    pub fn key(&self) -> Result<SecretKey> {
        if let Some(bytes) = self.read("key")? {
            return Ok(SecretKey::from_bytes(bytes.as_slice().try_into().context("key")?));
        }
        let key = SecretKey::generate();
        self.write("key", &key.to_bytes())?;
        Ok(key)
    }

    /// When, which phone and what happened. Never what was typed or shown.
    pub fn log(&self, phone: &str, event: &str) {
        let path = self.path("log");
        if fs::metadata(&path).is_ok_and(|m| m.len() > LOG_LIMIT) {
            let _ = fs::rename(&path, self.path("log.1"));
        }
        if let Ok(mut file) = fs::OpenOptions::new().append(true).create(true).mode(0o600).open(&path) {
            let _ = set_file_mode(&file, 0o600);
            let _ = writeln!(file, "{} {phone}: {event}", now());
        }
    }
}
