//! One writer at a time over an Arsenal folder. A settings file or a selection is read, changed
//! and written back; a synchronization that applied another computer's version in between would
//! be undone without anyone noticing. Every writer, and a whole synchronization run, holds this.

use std::cell::RefCell;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use nix::fcntl::{Flock, FlockArg};

thread_local! {
    static HELD: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

pub struct Guard(Option<(Flock<File>, PathBuf)>);

/// Waits for the folder's lock. A thread that already holds it goes on: a synchronization writes
/// through the same functions the interface does.
pub fn hold(directory: &Path) -> io::Result<Guard> {
    if HELD.with(|held| held.borrow().iter().any(|path| path == directory)) {
        return Ok(Guard(None));
    }
    crate::native::store::private_dir(directory)?;
    let file = File::create(directory.join(".write.lock"))?;
    let lock = Flock::lock(file, FlockArg::LockExclusive).map_err(|(_, error)| io::Error::from(error))?;
    HELD.with(|held| held.borrow_mut().push(directory.to_owned()));
    Ok(Guard(Some((lock, directory.to_owned()))))
}

impl Guard {
    pub(super) fn none() -> Self {
        Guard(None)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some((_, directory)) = &self.0 {
            HELD.with(|held| held.borrow_mut().retain(|path| path != directory));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_second_writer_waits_and_the_same_thread_does_not() {
        let dir = std::env::temp_dir().join(format!("arsenal-lock-{}", uuid::Uuid::new_v4()));
        let first = hold(&dir).unwrap();
        drop(hold(&dir).unwrap());
        let (done, finished) = mpsc::channel();
        let other = dir.clone();
        let writer = std::thread::spawn(move || {
            let choice = crate::arsenal::role_instructions::Choice::Role { role: "texto".into() };
            crate::arsenal::role_instructions::set(&other, "one", &choice).unwrap();
            done.send(()).unwrap();
        });
        assert!(finished.recv_timeout(Duration::from_millis(200)).is_err());
        drop(first);
        finished.recv_timeout(Duration::from_secs(5)).unwrap();
        writer.join().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
