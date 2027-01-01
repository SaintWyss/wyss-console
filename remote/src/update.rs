//! `wyss-remote update`: looks for a newer release of Wyss Console and installs it with the installer it
//! brings. Only the window asks for it, when the owner presses the button: a phone cannot.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use crate::store::{Store, private_dir};

const LATEST: &str = "https://api.github.com/repos/SaintWyss/wyss-console/releases/latest";
/// The installer of this system. Programs already installed look for this name: releases keep it.
const ASSET: &str = if cfg!(windows) { "WyssConsole-setup.exe" } else { "wyss-console-linux-x86_64.tar.gz" };
const LIMIT: u64 = 300 << 20;
/// What the description of a release may take.
const ANSWER: usize = 1 << 20;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    /// `sha256:` and the sum, as GitHub computed it.
    digest: Option<String>,
    browser_download_url: String,
}

#[derive(Debug)]
struct Newer {
    version: String,
    url: String,
    size: u64,
    sum: String,
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version.split('.').map(|p| p.bytes().all(|b| b.is_ascii_digit()).then(|| p.parse().ok()).flatten()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// The release, if it is later than `current`.
fn newer(release: Release, current: &str) -> Result<Option<Newer>> {
    let version = release.tag_name.strip_prefix('v').unwrap_or_default();
    let (offered, current) = (numbers(version).context("bad_release")?, numbers(current).context("bad_version")?);
    if offered <= current {
        return Ok(None);
    }
    let asset = release.assets.into_iter().find(|a| a.name == ASSET).context("bad_release")?;
    let sum = asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).unwrap_or_default().to_ascii_lowercase();
    ensure!(sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()) && asset.size <= LIMIT, "bad_release");
    Ok(Some(Newer { version: version.into(), url: asset.browser_download_url, size: asset.size, sum }))
}

fn client(https_only: bool) -> Result<reqwest::Client> {
    // An error says that there is one already.
    let _ = std::sync::Arc::unwrap_or_clone(iroh::tls::default_provider()).install_default();
    Ok(reqwest::Client::builder()
        .user_agent("wyss-console")
        .https_only(https_only)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .build()?)
}

async fn latest(client: &reqwest::Client, url: &str, current: &str) -> Result<Option<Newer>> {
    let mut answer = client.get(url).send().await.context("offline")?;
    ensure!(answer.status().is_success(), "unavailable");
    let mut text = Vec::new();
    while let Some(part) = answer.chunk().await.context("offline")? {
        ensure!(text.len() + part.len() <= ANSWER, "bad_release");
        text.extend_from_slice(&part);
    }
    newer(serde_json::from_slice(&text).context("bad_release")?, current)
}

/// Leaves in `to` what the release says, or nothing.
async fn download(client: &reqwest::Client, newer: &Newer, to: &Path) -> Result<()> {
    let mut answer = client.get(&newer.url).send().await.context("offline")?;
    ensure!(answer.status().is_success(), "unavailable");
    let mut file = fs::File::create_new(to).context("disk")?;
    let (mut sum, mut size) = (Sha256::new(), 0);
    while let Some(part) = answer.chunk().await.context("offline")? {
        size += part.len() as u64;
        ensure!(size <= newer.size, "damaged");
        sum.update(&part);
        file.write_all(&part).context("disk")?;
    }
    file.sync_all().context("disk")?;
    // Windows does not start a program somebody is writing.
    drop(file);
    let sum: String = sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if size != newer.size || sum != newer.sum {
        fs::remove_file(to)?;
        anyhow::bail!("damaged");
    }
    Ok(())
}

/// A program that was not put there by the installer is not for the installer to replace.
fn replaceable(program: &Path) -> Result<()> {
    ensure!(cfg!(target_arch = "x86_64"), "not_installed");
    let folder = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute()).context("not_installed");
    #[cfg(windows)]
    {
        let base = folder("LOCALAPPDATA")?.join("Programs").join("WyssConsole");
        let (base, program) = (nix::port::fs::canonicalize(base).context("not_installed")?, nix::port::fs::canonicalize(program)?);
        ensure!(program.starts_with(base), "not_installed");
    }
    #[cfg(unix)]
    {
        let base = folder("HOME")?.join(".local/opt");
        let home = program.parent().and_then(Path::parent).context("not_installed")?;
        let is = |name: &str| fs::canonicalize(base.join(name)).is_ok_and(|p| p == home);
        // The next install removes that folder, with what runs from it.
        ensure!(!is("wyss-console-native.previous"), "reopen");
        ensure!(is("wyss-console-native") && home.join(".wyss-native-install").is_file(), "not_installed");
    }
    Ok(())
}

/// Runs a step of the installer; its last words go with the error.
fn run(command: &mut Command) -> Result<()> {
    let done = nix::port::process::quiet(command).stdin(Stdio::null()).output().context("not_run")?;
    let said = String::from_utf8_lossy(&done.stderr);
    ensure!(done.status.success(), "not_run\n{}", said.lines().last().unwrap_or_default());
    Ok(())
}

fn install_from(file: &Path, folder: &Path) -> Result<()> {
    if cfg!(windows) {
        return run(Command::new(file).arg("--quiet"));
    }
    let out = folder.join("new");
    fs::create_dir(&out).context("disk")?;
    run(Command::new("tar").arg("-xzf").arg(file).arg("-C").arg(&out).arg("--strip-components=1"))?;
    run(Command::new("bash").arg(out.join("install.sh")).arg("install"))
}

/// The version that is later than `current`, if there is one.
#[tokio::main(flavor = "current_thread")]
pub async fn check(current: &str) -> Result<Option<String>> {
    Ok(latest(&client(true)?, LATEST, current).await?.map(|n| n.version))
}

/// Installs the last release and says which one it is.
#[tokio::main(flavor = "current_thread")]
pub async fn install(current: &str) -> Result<String> {
    replaceable(&std::env::current_exe()?)?;
    let client = client(true)?;
    let newer = latest(&client, LATEST, current).await?.context("nothing_new")?;
    let base = Store::default_dir()?.parent().context("disk")?.join("update");
    private_dir(&base).context("disk")?;
    let lock = fs::File::create(base.join("lock")).context("disk")?;
    lock.try_lock().ok().context("busy")?;
    let folder = base.join("files");
    // What a download cut short left.
    let _ = fs::remove_dir_all(&folder);
    private_dir(&folder).context("disk")?;
    let file = folder.join(ASSET);
    let done = match download(&client, &newer, &file).await {
        Ok(()) => install_from(&file, &folder),
        Err(error) => Err(error),
    };
    let _ = fs::remove_dir_all(&folder);
    done.map(|()| newer.version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, net::TcpListener};

    fn release(tag: &str, digest: Option<&str>) -> Release {
        let asset = |name: &str| Asset { name: name.into(), size: 4, digest: digest.map(Into::into), browser_download_url: format!("https://x/{name}") };
        Release { tag_name: tag.into(), assets: vec![asset("SHA256SUMS"), asset(ASSET)] }
    }

    #[test]
    fn only_a_later_release_that_can_be_checked_is_offered() {
        let digest = format!("sha256:{}", "aB".repeat(32));
        let offered = |tag, current| newer(release(tag, Some(&digest)), current).map(|n| n.map(|n| n.version));
        assert_eq!(offered("v0.10.0", "0.9.9").unwrap().as_deref(), Some("0.10.0"));
        for (tag, current) in [("v0.3.0", "0.3.0"), ("v0.3.0", "0.10.0")] {
            assert_eq!(offered(tag, current).unwrap(), None);
        }
        for tag in ["0.4.0", "v0.4", "v0.4.0-rc1", "v0.+4.0", "v1.0.0.0", "v0..1", "v", ""] {
            assert!(offered(tag, "0.3.0").is_err(), "{tag}");
        }
        let found = newer(release("v1.0.0", Some(&digest)), "0.3.0").unwrap().unwrap();
        assert_eq!((found.url, found.sum), (format!("https://x/{ASSET}"), "ab".repeat(32)));
        for bad in [None, Some("sha256:abcd"), Some("md5:00")] {
            assert!(newer(release("v1.0.0", bad), "0.3.0").is_err());
        }
        let mut without = release("v1.0.0", Some(&digest));
        without.assets.pop();
        assert!(newer(without, "0.3.0").is_err());
    }

    /// Answers every request with the same body.
    fn serve(status: &'static str, body: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(body);
        });
        url
    }

    #[tokio::test]
    async fn what_arrives_different_is_not_kept() {
        let dir = std::env::temp_dir().join(format!("wyss-update-{}", std::process::id()));
        private_dir(&dir).unwrap();
        let (client, to) = (client(false).unwrap(), dir.join("file"));
        let right = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        let case = |url: &str, size, sum: &str| Newer { version: "1.0.0".into(), url: url.into(), size, sum: sum.into() };
        let url = serve("200 OK", b"test");
        download(&client, &case(&url, 4, right), &to).await.unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"test");
        fs::remove_file(&to).unwrap();
        for bad in [case(&url, 4, &"0".repeat(64)), case(&url, 5, right)] {
            assert_eq!(download(&client, &bad, &to).await.unwrap_err().to_string(), "damaged");
            assert!(!to.exists());
        }
        assert!(download(&client, &case(&url, 3, right), &to).await.is_err(), "longer than it said");
        let _ = fs::remove_file(&to);
        let gone = serve("404 Not Found", b"");
        assert!(download(&client, &case(&gone, 4, right), &to).await.is_err());
        assert_eq!(latest(&client, &gone, "0.3.0").await.unwrap_err().to_string(), "unavailable");
        assert_eq!(latest(&client, &url, "0.3.0").await.unwrap_err().to_string(), "bad_release");
        assert!(super::client(true).unwrap().get(&url).send().await.is_err(), "the real one only speaks https");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_build_that_was_not_installed_is_left_alone() {
        assert_eq!(replaceable(&std::env::current_exe().unwrap()).unwrap_err().to_string(), "not_installed");
    }
}
