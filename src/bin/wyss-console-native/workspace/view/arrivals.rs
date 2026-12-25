//! The notice for skills installed since the owner last looked. A launch with a selection has each
//! one off; here they choose which launches get it.

use std::collections::{BTreeMap, BTreeSet};

use wyss_console::arsenal::{environment, seen};

use super::*;

/// The new skills and the agents that have each one.
type Arrivals = BTreeMap<String, BTreeSet<String>>;
/// A launch that can take one of them, and the new skills it already has on.
struct Target {
    id: String,
    name: String,
    agent: String,
    on: BTreeSet<String>,
}
/// What was changed: skill name, launch id, on.
type Choices = Vec<(String, String, bool)>;

/// `None` when the launches could not be read: the skills stay new, to be asked about later.
fn look(places: &Places) -> Option<(Arrivals, Vec<Target>)> {
    let mut found = Arrivals::new();
    let directory = environment::directory()?;
    for agent in [CLAUDE, CODEX] {
        let new = model::installed_skills(places, agent, &places.home)
            .ok()
            .and_then(|installed| seen::unseen(&directory, agent, &installed).ok());
        for name in new.unwrap_or_default() {
            found.entry(name).or_default().insert(agent.to_owned());
        }
    }
    if found.is_empty() {
        return Some((found, Vec::new()));
    }
    let listing = launch::list_for_editor(places).ok()?;
    let store = arsenal::open_read_only().ok();
    let selections = match &store {
        Some(store) => store.selections().ok()?,
        None => Vec::new(),
    };
    let mut targets = Vec::new();
    for entry in listing.launches {
        let Kind::Session { agent, preset, .. } = &entry.kind else {
            continue;
        };
        if launch::is_fixed(&entry.id) || !found.values().any(|agents| agents.contains(agent)) {
            continue;
        }
        let on = match preset {
            // A launch without a selection loads everything installed.
            None => found.keys().cloned().collect(),
            Some(preset) => {
                let selection = selections.iter().find(|s| s.name == *preset && s.provider == *agent)?;
                let kept = if agent == CLAUDE {
                    environment::get(&directory, &selection.id).ok()?.map(|spec| spec.skills_on)
                } else {
                    environment::codex::get(&directory, &selection.id).ok()?.map(|spec| spec.skills_on)
                };
                kept.unwrap_or_default().into_iter().collect()
            }
        };
        targets.push(Target { id: entry.id.clone(), name: entry.name.clone(), agent: agent.clone(), on });
    }
    Some((found, targets))
}

/// The notice is answered: these names are not new any more.
fn announced(found: &Arrivals) {
    let Some(directory) = environment::directory() else {
        return;
    };
    for agent in [CLAUDE, CODEX] {
        let names: BTreeSet<String> = found
            .iter()
            .filter(|(_, agents)| agents.contains(agent))
            .map(|(name, _)| name.clone())
            .collect();
        if !names.is_empty() {
            let _ = seen::mark(&directory, agent, &names);
        }
    }
}

fn apply(places: &Places, choices: &Choices) -> Result<(), String> {
    let catalog = Catalog::load(places);
    let listing = launch::list_for_editor(places)?;
    for entry in &listing.launches {
        let Kind::Session { agent, .. } = &entry.kind else {
            continue;
        };
        let own: Vec<_> = choices.iter().filter(|(_, id, _)| *id == entry.id).collect();
        if own.is_empty() {
            continue;
        }
        let live = catalog.live_skills(agent, std::path::Path::new(&entry.directory))?;
        let store = catalog.store.as_ref().map(|store| store.lock().unwrap());
        let mut draft = Draft::load(places, Some(entry), agent, store.as_deref(), &live)?;
        for (name, _, on) in own {
            let copies = catalog
                .library
                .iter()
                .filter(|item| item.provider == *agent && item.kind == "skill" && item.name == *name)
                .map(|item| item.id.clone())
                .collect();
            draft.set_named(name, &copies, *on);
        }
        drop(store);
        if draft.dirty() {
            model::save(places, &draft)?;
        }
    }
    Ok(())
}

/// One box over all the others: on when every one is, half when only some are.
fn select_all(checks: &[gtk::CheckButton]) -> gtk::CheckButton {
    let all = gtk::CheckButton::with_label(&tr("Select all"));
    // Weak: each box looks at the rest, and holding them would keep the closed window alive.
    let boxes: Rc<Vec<_>> = Rc::new(checks.iter().map(|check| check.downgrade()).collect());
    let changing = Rc::new(Cell::new(false));
    let refresh: Rc<dyn Fn()> = {
        let (all, boxes, changing) = (all.downgrade(), boxes.clone(), changing.clone());
        Rc::new(move || {
            let Some(all) = all.upgrade() else {
                return;
            };
            if changing.replace(true) {
                return;
            }
            let on = boxes.iter().filter_map(|check| check.upgrade()).filter(|check| check.is_active()).count();
            all.set_active(on == boxes.len());
            all.set_inconsistent(on > 0 && on < boxes.len());
            changing.set(false);
        })
    };
    refresh();
    for check in checks {
        let refresh = refresh.clone();
        check.connect_toggled(move |_| refresh());
    }
    all.connect_toggled(move |all| {
        if changing.replace(true) {
            return;
        }
        all.set_inconsistent(false);
        for check in boxes.iter().filter_map(|check| check.upgrade()) {
            check.set_active(all.is_active());
        }
        changing.set(false);
    });
    all
}

fn show(screen: &Screen, found: Arrivals, targets: Vec<Target>, open: Rc<Cell<bool>>) {
    let Some(window) = screen.window.upgrade() else {
        return;
    };
    open.set(true);
    let dialog = gtk::Window::builder()
        .title(tr("New skill"))
        .transient_for(&window)
        .modal(true)
        .default_width(420)
        .build();
    dialog.set_application(window.application().as_ref());
    dialog.set_destroy_with_parent(true);
    let content = vertical(12);
    content.add_css_class("new-skill");
    dialog.set_child(Some(&content));
    content.append(&label(&tr("New skill"), "new-skill-title"));
    let skills = vertical(12);
    let mut boxes = Vec::new();
    for (name, agents) in &found {
        let group = vertical(4);
        group.append(&label(name, "new-skill-name"));
        for target in targets.iter().filter(|target| agents.contains(&target.agent)) {
            let check = gtk::CheckButton::with_label(&target.name);
            let on = target.on.contains(name);
            check.set_active(on);
            boxes.push((name.clone(), target.id.clone(), on, check.clone()));
            group.append(&check);
        }
        skills.append(&group);
    }
    let checks: Vec<_> = boxes.iter().map(|(_, _, _, check)| check.clone()).collect();
    if checks.len() > 1 {
        content.append(&select_all(&checks));
    }
    let scrolled = scroll(&skills);
    scrolled.set_propagate_natural_height(true);
    scrolled.set_max_content_height(360);
    content.append(&scrolled);
    let status = label("", "notice");
    status.set_visible(false);
    content.append(&status);
    let actions = horizontal(8);
    actions.set_halign(gtk::Align::End);
    let later = button(&tr("Not now"), "it");
    let turn_on = button(&tr("Save"), "primary");
    actions.append(&later);
    actions.append(&turn_on);
    content.append(&actions);

    // Closing it any other way answers it too: nothing is turned on.
    let answered = found.clone();
    let flag = open.clone();
    dialog.connect_close_request(move |_| {
        announced(&answered);
        flag.set(false);
        glib::Propagation::Proceed
    });
    let weak = dialog.downgrade();
    later.connect_clicked(move |_| {
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    let weak = dialog.downgrade();
    let screen = screen.clone();
    turn_on.connect_clicked(move |save| {
        let choices: Choices = boxes
            .iter()
            .filter(|(_, _, was, check)| check.is_active() != *was)
            .map(|(name, id, _, check)| (name.clone(), id.clone(), check.is_active()))
            .collect();
        let selected = screen.selected.borrow().clone();
        // The open editor holds its own copy of that launch: saving under it would lose one of the two.
        if screen.unsaved.get() && choices.iter().any(|(_, id, _)| Some(id) == selected.as_ref()) {
            status.set_text(&tr("Save the open launch first."));
            status.set_visible(true);
            return;
        }
        save.set_sensitive(false);
        let (places, io, screen) = (screen.places.clone(), screen.io.clone(), screen.clone());
        let (weak, status, save) = (weak.clone(), status.clone(), save.clone());
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                let _writing = io.lock().unwrap();
                apply(&places, &choices)
            })
            .await
            .unwrap_or_else(|_| Err(tr(CATALOG_UNAVAILABLE)));
            match result {
                Ok(()) => {
                    if let Some(dialog) = weak.upgrade() {
                        dialog.close();
                    }
                    // Reopening would drop what is typed in the editor.
                    if !screen.unsaved.get() {
                        screen.reload(selected.map(Pending::Open));
                    }
                }
                Err(error) => {
                    status.set_text(&error);
                    status.set_visible(true);
                    save.set_sensitive(true);
                }
            }
        });
    });
    dialog.present();
}

/// Looks whenever Workspace comes into view and when the owner's skill folders change under it.
pub(super) fn watch(root: &gtk::Box, screen: &Screen) {
    let open = Rc::new(Cell::new(false));
    let check: Rc<dyn Fn()> = {
        let screen = screen.clone();
        let open = open.clone();
        Rc::new(move || {
            if open.get() {
                return;
            }
            let (screen, open) = (screen.clone(), open.clone());
            let places = screen.places.clone();
            glib::spawn_future_local(async move {
                let Ok(Some((found, targets))) = gio::spawn_blocking(move || look(&places)).await else {
                    return;
                };
                if found.is_empty() || open.get() {
                    return;
                }
                if targets.is_empty() {
                    announced(&found);
                    return;
                }
                show(&screen, found, targets, open);
            });
        })
    };
    let mapped = check.clone();
    root.connect_map(move |_| mapped());
    let changes = Rc::new(Cell::new(0u64));
    let monitors: Vec<gio::FileMonitor> = [".claude/skills", ".agents/skills", ".codex/skills"]
        .iter()
        .filter_map(|path| {
            let monitor = gio::File::for_path(screen.places.home.join(path))
                .monitor(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
                .ok()?;
            let (root, changes, check) = (root.downgrade(), changes.clone(), check.clone());
            monitor.connect_changed(move |_, _, _, _| {
                let change = changes.get().wrapping_add(1);
                changes.set(change);
                let (root, changes, check) = (root.clone(), changes.clone(), check.clone());
                // A skill arrives file by file: look once the folder is quiet.
                glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
                    if changes.get() == change && root.upgrade().is_some_and(|root| root.is_mapped()) {
                        check();
                    }
                });
            });
            Some(monitor)
        })
        .collect();
    root.connect_destroy(move |_| {
        for monitor in &monitors {
            monitor.cancel();
        }
    });
}
