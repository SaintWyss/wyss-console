//! Puts a newly installed skill in the Arsenal without being asked: into the library, and then its
//! group, use cases and sheets, written once by the owner's agent.
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

use wyss_console::{
    agentconfig::guide,
    arsenal::{enroll, environment, order::ClaudeRunner},
};

use super::{library, view};

/// Skills described by themselves in one run of the app. Someone who arrives with a hundred of
/// them asks for the rest with the button.
const MOST: usize = 10;

#[derive(Clone, Default)]
pub struct State {
    pub working: Option<String>,
    /// Skills left without a sheet: the agent failed, or there were too many.
    pub waiting: Vec<String>,
    /// Goes up each time something was written.
    pub written: u64,
}

static STATE: Mutex<State> = Mutex::new(State { working: None, waiting: Vec::new(), written: 0 });
/// The skills already asked about, whatever came of it: each is asked once. Held during a whole
/// pass, so there is one at a time.
static ASKED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

pub fn state() -> State {
    STATE.lock().unwrap().clone()
}

/// Asks again about what was left without a sheet.
pub fn retry() {
    std::thread::spawn(|| pass(true));
}

fn pass(again: bool) {
    // A skill that arrives during another pass waits for its turn; a second click does not.
    let asked = if again { ASKED.try_lock().ok() } else { ASKED.lock().ok() };
    let Some(mut asked) = asked else { return };
    if again {
        asked.clear();
    }
    // The sheets another computer already wrote come first.
    let _ = library::synchronize();
    if library::import_new().is_ok_and(|copied| copied > 0) {
        STATE.lock().unwrap().written += 1;
    }
    let Some(directory) = environment::directory() else { return };
    let Some((guide, places)) = guide::scan_process() else { return };
    let Ok(pending) = enroll::pending(&directory, &guide) else { return };
    let runner = view::find_claude().map(|executable| ClaudeRunner { executable });
    let mut waiting = Vec::new();
    for skill in pending {
        let (key, name) = (skill.key.clone(), skill.name.clone());
        let written = match &runner {
            Some(runner) if asked.len() < MOST && asked.insert(key) => {
                STATE.lock().unwrap().working = Some(name.clone());
                let subject = enroll::subject(skill, &places);
                enroll::run(&directory, &subject, &Arc::new(AtomicBool::new(false)), runner).is_ok()
            }
            _ => false,
        };
        if written {
            STATE.lock().unwrap().written += 1;
        } else {
            waiting.push(name);
        }
    }
    let mut state = STATE.lock().unwrap();
    state.working = None;
    state.waiting = waiting;
    drop(state);
    let _ = library::synchronize();
}

/// Looks when the app starts and when a skill folder appears, once the folders are quiet: a skill
/// arrives file by file.
pub fn start() {
    if std::env::var("WYSS_ARSENAL_ENROLL").is_ok_and(|value| value == "off") {
        return;
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return };
    gtk::glib::spawn_future_local(async move {
        let (mut done, mut last) = (None, None);
        loop {
            gtk::glib::timeout_future_seconds(5).await;
            let (home, looked) = (home.clone(), done.clone());
            let Ok(now) = gtk::gio::spawn_blocking(move || enroll::installed_names(&home)).await else { break };
            if last.as_ref() == Some(&now) && looked.as_ref() != Some(&now) {
                done = Some(now.clone());
                if gtk::gio::spawn_blocking(|| pass(false)).await.is_err() {
                    break;
                }
            }
            last = Some(now);
        }
    });
}
