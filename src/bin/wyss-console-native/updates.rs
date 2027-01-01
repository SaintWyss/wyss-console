//! Settings → About: looks for a newer release and installs it. `wyss-remote update` does the work.
use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::i18n::{tr, trf};
use crate::personalization::{button, label};
use crate::t;

fn failure_text(code: &str) -> &'static str {
    match code {
        "offline" => t!("No internet connection. Try again."),
        "unavailable" | "bad_release" => t!("The new version could not be read. Try again later."),
        "damaged" => t!("The download arrived damaged. Nothing was installed."),
        "disk" => t!("The download could not be saved. Check the free space."),
        "busy" => t!("Another update is in progress."),
        "reopen" => t!("There is a newer version installed. Close this window and open it again."),
        "not_installed" => t!("This copy was not put here by the installer. Update it the way you got it."),
        _ => t!("The update could not be installed. This version stays."),
    }
}

/// What to say of a failure: its code and, on another line, the last words of the installer.
fn failure(error: &str) -> String {
    let (code, detail) = error.split_once('\n').unwrap_or((error, ""));
    let text = tr(failure_text(code));
    if detail.is_empty() { text } else { format!("{text} {detail}") }
}

pub fn build(panel: &gtk::Box, current: &'static str) {
    let act = button(t!("Check for updates"), "secondary");
    let text = label("", "hint");
    text.set_visible(false);
    let slot = crate::settings::field(panel, t!("Updates"), &act, None);
    if let Some(copy) = slot.prev_sibling().and_downcast::<gtk::Box>() {
        copy.append(&text);
    }
    act.update_relation(&[gtk::accessible::Relation::DescribedBy(&[text.upcast_ref()])]);
    let say = move |message: &str| {
        text.set_text(message);
        text.set_visible(true);
    };
    // The version the button installs; none while it only looks for one.
    let found: Rc<RefCell<Option<String>>> = Rc::default();
    act.connect_clicked(move |act| {
        let installing = found.borrow().is_some();
        act.set_sensitive(false);
        say(&tr(if installing { t!("Downloading and installing… It can take a few minutes.") } else { t!("Looking for a new version…") }));
        let (act, say, found) = (act.clone(), say.clone(), found.clone());
        glib::spawn_future_local(async move {
            let op = if installing { "install" } else { "check" };
            let answer = gio::spawn_blocking(move || crate::phones::remote(&["update", op, current])).await.unwrap_or_else(|_| Err("unknown".into()));
            match answer.as_ref().map(|a| a["version"].as_str()) {
                // The button stays off: installing twice would remove the files this window runs from.
                Ok(Some(version)) if installing => {
                    return say(&trf("Version {version} is installed. Close this window and open it again to use it; your terminals stay open.", &[("version", version)]));
                }
                Ok(Some(version)) => {
                    say(&trf("Version {version} is available.", &[("version", version)]));
                    act.set_label(&tr("Update"));
                    act.remove_css_class("secondary");
                    act.add_css_class("primary");
                    found.replace(Some(version.to_owned()));
                }
                Ok(None) => say(&tr("You have the latest version.")),
                Err(error) => say(&failure(error)),
            }
            act.set_sensitive(true);
        });
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_failure_brings_the_last_words_of_the_installer() {
        assert_eq!(super::failure("damaged"), "The download arrived damaged. Nothing was installed.");
        assert_eq!(super::failure("not_run\nno space"), "The update could not be installed. This version stays. no space");
    }
}
