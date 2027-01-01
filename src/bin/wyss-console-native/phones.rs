//! Settings → Phones: turns access on, links a phone with a code and removes phones. Everything goes
//! through `wyss-remote ctl`, which is the only one that touches the network and the list.
use std::cell::{Cell, RefCell};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};

use crate::i18n::{tr, trf};
use crate::{launches, native, phone_pages};
use crate::personalization::{button, clear, horizontal, label, vertical};
use crate::t;

const POLL: Duration = Duration::from_secs(1);

fn ctl(op: &str, arg: &str) -> Result<Value, String> {
    remote(&["ctl", op, arg])
}

/// One call to `wyss-remote`, the program installed next to this one that uses the network.
pub fn remote(args: &[&str]) -> Result<Value, String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name(format!("wyss-remote{}", std::env::consts::EXE_SUFFIX));
    let verified = wyss_console::screen::locate::verify(&program, nix::unistd::getuid().as_raw()).map_err(str::to_owned)?;
    let output = nix::port::process::quiet(&mut Command::new(verified.exec_path()))
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let mut answer: Value = serde_json::from_slice(&output.stdout).map_err(|_| "no_answer".to_owned())?;
    match answer.get_mut("ok") {
        Some(ok) => Ok(ok.take()),
        None => Err(answer["err"]["code"].as_str().unwrap_or("unknown").to_owned()),
    }
}

/// `wyss-console remote launches` and `wyss-console remote launch ID`, asked by `wyss-remote`. The
/// phone names a saved launch, and the project it expects it to open when it brings a request for it; what the owner has not approved here does not start.
/// The rest are the pages it can read, see `phone_pages`, and a few preferences of the window.
pub fn command(args: &[String]) -> Value {
    let service = wyss_console::settings::SettingsService::glance();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // The app is in Spanish, whatever this computer's window speaks.
    let own = matches!(args[..], ["launches" | "launch", ..]);
    crate::i18n::set(if own { crate::settings::language(crate::settings::Snapshot::load(&service).preferences()) } else { crate::i18n::Lang::Es });
    let answer = match args[..] {
        ["launches"] => saved(),
        ["launch", id] => launch(id, None),
        ["launch", id, root] => launch(id, Some(root)),
        ["projects"] => Ok(phone_pages::projects()),
        ["project", id] => phone_pages::project(id),
        ["chapter", id, name] => phone_pages::chapter(id, name),
        ["arsenal"] => Ok(crate::arsenal::for_phone()),
        ["sheet", key] => crate::arsenal::sheet_for_phone(key).ok_or_else(|| json!({"code": "bad_request"})),
        ["presets"] => phone_pages::presets(),
        ["settings"] => Ok(crate::settings::for_phone(&service)),
        ["setting", name, value] => match crate::settings::change_from_phone(&service, name, value) {
            Some(done) => done.map_err(refused),
            None => Err(json!({"code": "bad_request"})),
        },
        _ => Err(json!({"code": "bad_request"})),
    };
    answer.map_or_else(|err| json!({"err": err}), |ok| json!({"ok": ok}))
}

fn refused(text: String) -> Value {
    json!({"code": "refused", "text": text})
}

fn saved() -> Result<Value, Value> {
    let folder = launches::folder().ok_or_else(|| json!({"code": "internal"}))?;
    let mut list = launches::read_folder(&folder, &system()).launches;
    launches::order(&mut list, &std::env::var("HOME").unwrap_or_default());
    Ok(list.iter().map(|l| json!({"id": l.id, "name": l.name, "kind": l.type_name(), "full_access": l.full_access()})).collect())
}

fn system() -> launches::System {
    launches::System::here()
}

fn launch(id: &str, root: Option<&str>) -> Result<Value, Value> {
    let folder = launches::folder().ok_or_else(|| json!({"code": "internal"}))?;
    let (launch, print) = launches::get_with_fingerprint(&folder, id, &system()).map_err(refused)?;
    // The fingerprint keeps it the same until it opens.
    if root.is_some_and(|root| phone_pages::root(&launch).is_none_or(|now| now != std::path::Path::new(root))) {
        return Err(json!({"code": "moved"}));
    }
    let socket = wyss_console::host::server::socket_path().ok_or_else(|| json!({"code": "host_unavailable"}))?;
    let host = crate::host::Host::new(socket);
    let home = native::launcher(&host).map_err(|e| refused(native::Refusal::from(e).0))?.home
        .or_else(|| std::env::var("HOME").ok()).unwrap_or_default();
    let approvals = wyss_console::launch::Approvals::from_env();
    let opened = native::open_launch_select(&host, &launch, &print, &home, &native::run_before, approvals.as_ref(), &|launch, agent, directory, restart| {
        if crate::project_instructions::emptied(launch, directory) {
            return Ok(false);
        }
        crate::project_instructions::select(launch, agent, directory, restart, crate::project_instructions::Review::repeat)
    });
    match opened.map_err(|e| refused(e.0))? {
        native::Opened::Terminal { terminal_id, title } => Ok(json!({"terminal_id": terminal_id, "title": title, "notes": []})),
        native::Opened::Agent { started, title, notes } => Ok(json!({"terminal_id": started.terminal_id, "title": title, "notes": notes})),
        native::Opened::NeedsApproval(_) => Err(json!({"code": "needs_approval"})),
        native::Opened::Cancelled => Err(json!({"code": "needs_review"})),
    }
}

/// Brings the link back with the window, if access is on and there is a phone for it.
pub fn start() {
    std::thread::spawn(|| { let _ = ctl("start", ""); });
}

fn failure_text(code: &str) -> &'static str {
    match code {
        "offline" => t!("No internet connection. Try again."),
        "missing" => t!("This installation does not include phone access."),
        "too_many" => t!("There are already 8 phones. Remove one first."),
        "nobody_waiting" => t!("The phone stopped waiting. Show another code."),
        _ => t!("Phone access did not respond. Try again."),
    }
}

/// Black modules on white with the quiet border a reader needs, whatever the theme.
fn qr(width: usize, cells: &str) -> Option<gdk::MemoryTexture> {
    const SCALE: usize = 6;
    const BORDER: usize = 4;
    let cells = cells.as_bytes();
    if width == 0 || width > 177 || cells.len() != width * width {
        return None;
    }
    let side = (width + 2 * BORDER) * SCALE;
    let mut pixels = Vec::with_capacity(side * side * 3);
    for y in 0..side {
        for x in 0..side {
            let inside = |v: usize| (v / SCALE).checked_sub(BORDER).filter(|v| *v < width);
            let dark = inside(x).zip(inside(y)).is_some_and(|(x, y)| cells[y * width + x] == b'1');
            pixels.extend_from_slice(&[if dark { 0 } else { 255 }; 3]);
        }
    }
    Some(gdk::MemoryTexture::new(side as i32, side as i32, gdk::MemoryFormat::R8g8b8, &glib::Bytes::from_owned(pixels), side * 3))
}

fn seen(at: i64) -> String {
    glib::DateTime::from_unix_local(at)
        .and_then(|d| d.format("%d/%m/%Y %H:%M"))
        .map_or_else(|_| String::new(), |at| trf("Last seen: {at}", &[("at", &at)]))
}

struct Page {
    access: gtk::Switch,
    list: gtk::Box,
    link: gtk::Button,
    pairing: gtk::Box,
    left: gtk::Label,
    failure: gtk::Label,
    /// The code on screen.
    code: RefCell<Option<Value>>,
    /// What the list and the pairing box were drawn from.
    drawn: RefCell<Value>,
    busy: Cell<bool>,
    /// While the switch follows the answer it is not the owner who moves it.
    following: Cell<bool>,
}

impl Page {
    fn fail(&self, code: Option<&str>) {
        self.failure.set_visible(code.is_some());
        self.failure.set_text(&code.map_or_else(String::new, |code| tr(failure_text(code))));
    }

    fn ask(self: &Rc<Self>, op: &'static str, arg: &str) {
        let quiet = op == "status";
        if self.busy.replace(true) {
            // What the owner asked for waits for the refresh in flight; another refresh does not.
            if !quiet {
                let (page, arg) = (self.clone(), arg.to_owned());
                glib::timeout_add_local_once(Duration::from_millis(50), move || page.ask(op, &arg));
            }
            return;
        }
        if !quiet {
            self.access.set_sensitive(false);
            self.link.set_sensitive(false);
            self.fail(None);
        }
        let (page, arg) = (self.clone(), arg.to_owned());
        glib::spawn_future_local(async move {
            let answer: Result<(Option<Value>, Value), String> = gio::spawn_blocking(move || {
                let answer = ctl(op, &arg)?;
                if op != "pair" {
                    return Ok((None, answer));
                }
                Ok((Some(answer), ctl("status", "")?))
            }).await.unwrap_or_else(|_| Err("unknown".into()));
            page.busy.set(false);
            match answer {
                Ok((code, status)) => {
                    if code.is_some() {
                        page.code.replace(code);
                    }
                    page.show(&status);
                }
                Err(code) => {
                    if !quiet || code == "missing" {
                        page.fail(Some(&code));
                    }
                    page.access.set_sensitive(code != "missing");
                    if !quiet {
                        // The switch goes back to what is true.
                        page.ask("status", "");
                    }
                }
            }
        });
    }

    fn show(self: &Rc<Self>, status: &Value) {
        let enabled = status["enabled"] == true;
        self.following.set(true);
        self.access.set_active(enabled);
        self.following.set(false);
        self.access.set_sensitive(true);
        let seconds = status["seconds"].as_u64();
        if seconds.is_none() {
            self.code.replace(None);
        }
        let room = status["phones"].as_array().is_some_and(|p| p.len() < 8);
        self.link.set_sensitive(enabled && room && seconds.is_none());
        self.left.set_text(&seconds.map_or_else(String::new, |s| {
            trf("Works once. Expires in {time}.", &[("time", &format!("{}:{:02}", s / 60, s % 60))])
        }));
        let mut view = status.clone();
        view["seconds"] = seconds.is_some().into();
        view["code"] = self.code.borrow().as_ref().map_or(Value::Null, |c| c["code"].clone());
        if *self.drawn.borrow() == view {
            return;
        }
        self.drawn.replace(view);
        self.draw_list(status);
        self.draw_pairing(status);
    }

    fn draw_list(self: &Rc<Self>, status: &Value) {
        clear(&self.list);
        for phone in status["phones"].as_array().into_iter().flatten() {
            let (id, name) = (phone["id"].as_str().unwrap_or_default().to_owned(), phone["name"].as_str().unwrap_or_default().to_owned());
            let row = horizontal(24);
            row.add_css_class("row");
            let copy = vertical(3);
            copy.set_hexpand(true);
            copy.append(&label(&name, "lbl"));
            let state = if phone["connected"] == true { tr("Connected now") } else { seen(phone["seen_at"].as_i64().unwrap_or(0)) };
            copy.append(&label(&state, "hint"));
            row.append(&copy);
            let remove = button(t!("Remove…"), "danger");
            remove.set_valign(gtk::Align::Center);
            remove.connect_clicked({
                let page = Rc::downgrade(self);
                move |remove| {
                    let dialog = gtk::AlertDialog::builder()
                        .modal(true)
                        .message(trf("Remove {name}?", &[("name", &name)]))
                        .detail(tr("It is disconnected right away. To use it again you link it with another code."))
                        .buttons([tr("Cancel"), tr("Remove")])
                        .default_button(0)
                        .cancel_button(0)
                        .build();
                    let (page, id) = (page.clone(), id.clone());
                    let window = remove.root().and_downcast::<gtk::Window>();
                    dialog.choose(window.as_ref(), gio::Cancellable::NONE, move |answer| {
                        if answer == Ok(1) && let Some(page) = page.upgrade() {
                            page.ask("remove", &id);
                        }
                    });
                }
            });
            row.append(&remove);
            self.list.append(&row);
        }
    }

    fn act(self: &Rc<Self>, key: &'static str, class: &str, op: &'static str, arg: &str) -> gtk::Button {
        let button = button(key, class);
        let (page, arg) = (Rc::downgrade(self), arg.to_owned());
        button.connect_clicked(move |_| {
            if let Some(page) = page.upgrade() { page.ask(op, &arg); }
        });
        button
    }

    fn draw_pairing(self: &Rc<Self>, status: &Value) {
        self.left.unparent();
        clear(&self.pairing);
        let waiting = &status["waiting"];
        if let Some(id) = waiting["id"].as_str() {
            let copy = vertical(12);
            copy.append(&label(&trf("Link {name}?", &[("name", waiting["name"].as_str().unwrap_or_default())]), "lbl"));
            // The same six characters of its key are on the phone: a name can be copied, this cannot.
            let check = id.get(..6).unwrap_or(id).to_uppercase();
            copy.append(&label(&trf("Link it only if the phone shows {code}.", &[("code", &check)]), "lbl"));
            copy.append(&label(&tr("It will be able to use every terminal of this computer."), "hint"));
            let actions = horizontal(8);
            actions.append(&self.act(t!("Do not link"), "secondary", "reject", id));
            actions.append(&self.act(t!("Link"), "primary", "accept", id));
            copy.append(&actions);
            self.pairing.append(&copy);
        } else if let Some(code) = self.code.borrow().as_ref() {
            let Some(texture) = qr(code["width"].as_u64().unwrap_or(0) as usize, code["cells"].as_str().unwrap_or_default()) else { return };
            let picture = gtk::Picture::for_paintable(&texture);
            picture.set_size_request(240, 240);
            picture.set_can_shrink(true);
            picture.set_halign(gtk::Align::Start);
            picture.set_alternative_text(Some(&tr("Code to link a phone")));
            self.pairing.append(&picture);
            let copy = vertical(12);
            copy.set_valign(gtk::Align::Center);
            copy.append(&label(&tr("Scan this code with the phone app"), "lbl"));
            copy.append(&self.left);
            let actions = horizontal(8);
            let copy_code = button(t!("Copy code"), "secondary");
            let text = code["code"].as_str().unwrap_or_default().to_owned();
            copy_code.connect_clicked(move |button| button.clipboard().set_text(&text));
            actions.append(&copy_code);
            actions.append(&self.act(t!("Cancel"), "secondary", "cancel", ""));
            copy.append(&actions);
            self.pairing.append(&copy);
        }
        self.pairing.set_visible(self.pairing.first_child().is_some());
    }
}

pub fn build() -> gtk::Widget {
    let panel = vertical(0);
    panel.add_css_class("settings-panel");
    panel.add_css_class("phones");
    panel.append(&crate::settings::heading(t!("Phones"), Some(t!("Use the terminals of this computer from your phone."))));
    let failure = label("", "settings-notice");
    failure.add_css_class("settings-error");
    failure.set_visible(false);
    panel.append(&failure);

    let access = gtk::Switch::new();
    access.add_css_class("sw");
    access.set_sensitive(false);
    crate::settings::field(&panel, t!("Phone access"), &access,
        Some(&tr("Whoever has a linked and unlocked phone controls this computer.")));
    let list = vertical(0);
    panel.append(&list);
    let link = button(t!("Link a phone"), "primary");
    link.set_sensitive(false);
    crate::settings::field(&panel, t!("Add a phone"), &link, None);
    let pairing = horizontal(24);
    pairing.add_css_class("phone-pairing");
    pairing.set_visible(false);
    panel.append(&pairing);

    let page = Rc::new(Page {
        access: access.clone(), list, link: link.clone(), pairing, failure,
        left: label("", "hint"),
        code: RefCell::default(), drawn: RefCell::default(), busy: Cell::new(false), following: Cell::new(false),
    });
    access.connect_active_notify({
        let page = Rc::downgrade(&page);
        move |access| {
            if let Some(page) = page.upgrade() && !page.following.get() {
                page.ask(if access.is_active() { "on" } else { "off" }, "");
            }
        }
    });
    link.connect_clicked({
        let page = Rc::downgrade(&page);
        move |_| if let Some(page) = page.upgrade() { page.ask("pair", ""); }
    });
    page.ask("status", "");
    // The page lives while it is the one in Settings; leaving it with a code on screen voids the code.
    glib::timeout_add_local(POLL, {
        let panel = panel.downgrade();
        let page = page.clone();
        move || {
            let Some(panel) = panel.upgrade().filter(|p| p.parent().is_some()) else {
                if page.code.take().is_some() {
                    std::thread::spawn(|| { let _ = ctl("cancel", ""); });
                }
                return glib::ControlFlow::Break;
            };
            if crate::personalization::in_view(&panel) { page.ask("status", ""); }
            glib::ControlFlow::Continue
        }
    });
    panel.upcast()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_qr_keeps_its_modules_and_a_malformed_one_is_not_drawn() {
        use gtk::prelude::*;
        let texture = super::qr(2, "1001").unwrap();
        assert_eq!((texture.width(), texture.height()), (60, 60));
        let mut pixels = vec![0u8; 60 * 60 * 4];
        texture.download(&mut pixels, 240);
        let dark = |x: usize, y: usize| pixels[(y * 60 + x) * 4] == 0;
        assert!(dark(24, 24) && dark(35, 35));
        assert!(!dark(30, 24) && !dark(24, 30) && !dark(0, 0) && !dark(59, 59));
        for (width, cells) in [(0, ""), (2, "100"), (178, "1")] {
            assert!(super::qr(width, cells).is_none());
        }
    }
}
