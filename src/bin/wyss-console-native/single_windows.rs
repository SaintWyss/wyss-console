//! One window per account. On Linux the session bus tells a second `wyss-console …` that a window
//! is open; Windows has no such bus, so the window listens beside the host's socket, in the same
//! private folder and with the same check of who is at the other end.
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use nix::port::net::{UnixListener, UnixStream, peer_is_me};
use serde::{Deserialize, Serialize};

const MAX: usize = 64 * 1024;
const WAIT: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize)]
pub struct Call {
    pub args: Vec<String>,
    pub cwd: Option<String>,
}

fn path() -> Option<PathBuf> {
    // A window over a test's own host is a window apart.
    if std::env::var_os("WYSS_CONSOLE_HOST").is_some() {
        return None;
    }
    Some(wyss_console::host::server::runtime_dir()?.join("window.sock"))
}

/// Hands the call to the window that is open; `None` when there is none.
pub fn send(call: &Call) -> Option<bool> {
    wyss_console::host::server::check_runtime_dir().ok()?;
    let mut stream = UnixStream::connect(path()?).ok().filter(peer_is_me)?;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn AllowSetForegroundWindow(process: u32) -> i32;
    }
    // SAFETY: only lets the window that is open come to the front (ASFW_ANY).
    unsafe { AllowSetForegroundWindow(u32::MAX) };
    stream.set_read_timeout(Some(WAIT * 2)).ok()?;
    stream.write_all(&serde_json::to_vec(call).ok()?).ok()?;
    stream.shutdown(std::net::Shutdown::Write).ok()?;
    let mut answer = [0u8; 1];
    Some(stream.read_exact(&mut answer).is_ok() && answer[0] == 1)
}

/// Listens for later calls; `open` runs on the GTK thread and says whether it could.
pub fn listen(open: fn(Call) -> bool) {
    // The host makes the folder: by now it answered.
    let Some(Ok(listener)) = path().map(UnixListener::bind) else { return };
    std::thread::spawn(move || {
        while let Ok((mut stream, ())) = listener.accept() {
            if !peer_is_me(&stream) || stream.set_read_timeout(Some(WAIT)).is_err() {
                continue;
            }
            let mut bytes = Vec::new();
            if (&stream).take(MAX as u64 + 1).read_to_end(&mut bytes).is_err() || bytes.len() > MAX {
                continue;
            }
            let Ok(call) = serde_json::from_slice::<Call>(&bytes) else { continue };
            let (done, wait) = mpsc::channel();
            gtk::glib::MainContext::default().invoke(move || {
                let _ = done.send(open(call));
            });
            let _ = stream.write_all(&[u8::from(wait.recv_timeout(WAIT).unwrap_or(false))]);
        }
    });
}
