use std::cell::{Cell, RefCell};
use std::io::{self, Read};
#[cfg(unix)]
use nix::port::fs::MetadataExt;
use nix::port::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::rc::Rc;

use crate::personalization::{button, clear, horizontal, label, scroll, single_line, vertical};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use wyss_console::settings::{
    AppearanceTheme, CursorStyle, FONT_SIZE, Language, Preferences, SettingsFailure,
    SettingsService, SettingsView, Storage,
};

use crate::host::Host;
use crate::icons::{self, Icon};
use crate::i18n::{Lang, lang, tr, trf};
use crate::{t, theme::Theme};

pub const CSS: &str = include_str!("settings.css");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Landing {
    #[default]
    Console,
    Workspace,
    Personalization,
}

impl Landing {
    const ALL: [Self; 3] = [Self::Console, Self::Workspace, Self::Personalization];

    pub fn name(self) -> &'static str {
        match self {
            Self::Console => "console",
            Self::Workspace => "workspace",
            Self::Personalization => "personalization",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Console => t!("Console"),
            Self::Workspace => t!("Workspace"),
            Self::Personalization => t!("Personalization"),
        }
    }
}

// The landing page file lives in the `gtk-term` state directory beside the layout.
fn landing_path() -> Option<PathBuf> {
    let path = crate::layout::state_path()?;
    path.is_absolute()
        .then(|| path.with_file_name("landing-page"))
}

fn load_landing() -> Landing {
    let read = || {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(landing_path()?)
            .ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut value = String::new();
        file.take(32).read_to_string(&mut value).ok()?;
        Landing::ALL.into_iter().find(|page| page.name() == value)
    };
    read().unwrap_or_default()
}

fn save_landing(page: Landing) -> Result<(), SettingsFailure> {
    let save = || -> io::Result<()> {
        let path = landing_path().ok_or_else(|| io::Error::other("no state path"))?;
        let dir = path.parent().expect("landing path has a parent");
        if page != Landing::Console {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        let meta = match nix::port::fs::lmeta(dir) {
            Err(error) if error.kind() == io::ErrorKind::NotFound && page == Landing::Console => {
                return Ok(());
            }
            result => result?,
        };
        if !meta.is_dir()
            || meta.uid() != nix::unistd::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
        {
            return Err(io::Error::other("non-private state directory"));
        }
        if page == Landing::Console {
            return match std::fs::remove_file(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            };
        }
        glib::file_set_contents_full(
            path,
            page.name().as_bytes(),
            glib::FileSetContentsFlags::CONSISTENT | glib::FileSetContentsFlags::DURABLE,
            0o600,
        )
        .map_err(io::Error::other)
    };
    save().map_err(|_| SettingsFailure::NotSaved)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Values {
    shared: Preferences,
    landing: Landing,
}

impl Values {
    fn new(shared: Preferences, storage: Storage) -> Self {
        let landing = if storage == Storage::Ready {
            load_landing()
        } else {
            Landing::Console
        };
        Self { shared, landing }
    }

    fn change(mut self, change: Change) -> Self {
        match change {
            Change::Theme(value) => self.shared.interface.theme = value,
            Change::Language(value) => self.shared.interface.language = value,
            Change::Landing(value) => self.landing = value,
            Change::Font(value) => self.shared.terminal.font_size = value,
            Change::History(value) => self.shared.terminal.scrollback = value,
            Change::Cursor(value) => self.shared.terminal.cursor_style = value,
            Change::Blink(value) => self.shared.terminal.cursor_blink = value,
            Change::Reset => {
                self = Self {
                    shared: Preferences::default(),
                    landing: Landing::Console,
                }
            }
        }
        self
    }
}

pub fn appearance(preferences: Preferences) -> Theme {
    preferences.interface.theme
}

pub fn language(preferences: Preferences) -> Lang {
    match preferences.interface.language {
        Language::En => Lang::En,
        Language::Es => Lang::Es,
    }
}

#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Debug))]
enum Change {
    Theme(AppearanceTheme),
    Language(Language),
    Landing(Landing),
    Font(u8),
    History(u32),
    Cursor(CursorStyle),
    Blink(bool),
    Reset,
}

fn persist(
    service: &SettingsService,
    current: Values,
    change: Change,
) -> Result<SettingsView, SettingsFailure> {
    let next = current.change(change);
    match change {
        Change::Landing(_) => {
            let view = service.read();
            match view.storage {
                Storage::Newer => return Err(SettingsFailure::ReadOnly),
                Storage::Unavailable => return Err(SettingsFailure::NotSaved),
                _ => {}
            }
            save_landing(next.landing)?;
            if view.storage == Storage::Ready {
                return Ok(view);
            }
            service.change(|_| ()).map_err(|error| {
                let _ = save_landing(current.landing);
                error.code()
            })
        }
        Change::Reset => {
            let previous = load_landing();
            save_landing(next.landing)?;
            service.reset().map_err(|error| {
                let _ = save_landing(previous);
                error.code()
            })
        }
        // Over what is saved now: a phone may have changed another one meanwhile.
        _ => service
            .change(|now| *now = Values { shared: *now, landing: next.landing }.change(change).shared)
            .map_err(|error| error.code()),
    }
}

/// The preferences a linked phone can change: closed words and a bounded number, by name.
fn phone_options(name: &str) -> Option<Vec<(String, String, Change)>> {
    let word = |value: serde_json::Value| value.as_str().unwrap_or_default().to_owned();
    Some(match name {
        "theme" => crate::theme::ALL.map(|v| (word(serde_json::json!(v)), tr(theme_label(v)), Change::Theme(v))).to_vec(),
        "font" => FONT_SIZE.map(|v| (v.to_string(), format!("{v} px"), Change::Font(v))).collect(),
        "cursor" => CURSORS.into_iter().zip([t!("Block"), t!("Bar"), t!("Underline")])
            .map(|(v, label)| (word(serde_json::json!(v)), tr(label), Change::Cursor(v))).collect(),
        "language" => LANGUAGES.into_iter().zip(["English", "Español"])
            .map(|(v, label)| (word(serde_json::json!(v)), label.to_owned(), Change::Language(v))).collect(),
        _ => return None,
    })
}

/// Those preferences with what each can be and what it is now.
pub(super) fn for_phone(service: &SettingsService) -> serde_json::Value {
    let now = Snapshot::load(service).values;
    ["theme", "font", "cursor", "language"].into_iter().map(|name| {
        let options = phone_options(name).unwrap_or_default();
        let value = options.iter().find(|(_, _, change)| now.change(*change) == now).map(|(value, ..)| value.clone());
        serde_json::json!({"name": name, "value": value, "options": options.iter()
            .map(|(value, label, _)| serde_json::json!({"value": value, "label": label})).collect::<Vec<_>>()})
    }).collect()
}

/// Changes one. Without an answer, that is not one of them or not one of its values.
pub(super) fn change_from_phone(service: &SettingsService, name: &str, value: &str) -> Option<Result<serde_json::Value, String>> {
    let (.., change) = phone_options(name)?.into_iter().find(|(known, ..)| known == value)?;
    Some(persist(service, Snapshot::load(service).values, change).map(|_| for_phone(service)).map_err(|error| tr(failure_text(error))))
}

#[derive(Clone)]
pub(super) struct Snapshot {
    view: SettingsView,
    values: Values,
    saved: bool,
}

impl Snapshot {
    pub fn load(service: &SettingsService) -> Self {
        let view = service.read();
        let values = Values::new(view.preferences, view.storage);
        let saved = preferences_file_exists();
        Self { view, values, saved }
    }

    pub fn preferences(&self) -> Preferences {
        self.values.shared
    }
}

fn preferences_file_exists() -> bool {
    crate::prefs::path().is_some_and(|path| path.is_file())
}

fn status(storage: Storage, values: Values, saved: bool) -> &'static str {
    if storage == Storage::Ready
        && (values.landing != Landing::Console || saved)
    {
        t!("Saved on this computer")
    } else {
        t!("Defaults in use")
    }
}

fn notice(storage: Storage) -> Option<(&'static str, &'static str)> {
    Some(match storage {
        Storage::Ready => return None,
        Storage::Recovered => (
            t!("Your saved preferences could not be read"),
            t!(
                "They were set aside and the defaults are in use. Change a preference to save a new set, or reset to start clean."
            ),
        ),
        Storage::Newer => (
            t!("Saved by a newer version of Wyss Console"),
            t!(
                "These preferences were left as they are and the defaults are in use. They cannot be changed from this version until they are reset."
            ),
        ),
        Storage::Unsafe => (
            t!("Your saved preferences were not trusted"),
            t!(
                "The file is not private to you, so it was not read and the defaults are in use. Changing a preference replaces it."
            ),
        ),
        Storage::Unavailable => (
            t!("Preferences cannot be saved here"),
            t!(
                "The place they are kept in is not safely yours, so the defaults are in use and changes are not kept."
            ),
        ),
    })
}

fn failure_text(error: SettingsFailure) -> &'static str {
    match error {
        SettingsFailure::Invalid => t!("That value is not allowed."),
        SettingsFailure::ReadOnly => t!(
            "These preferences were saved by a newer version. Reset them to change them from this version."
        ),
        SettingsFailure::Internal | SettingsFailure::NotSaved => {
            t!("The preference could not be saved. Nothing was changed.")
        }
    }
}

struct Category {
    title: &'static str,
    icon: Icon,
    description: &'static str,
}

const CATEGORIES: [Category; 5] = [
    Category {
        title: t!("General"),
        icon: Icon::Settings,
        description: t!("How Wyss Console looks and behaves on this computer."),
    },
    Category {
        title: t!("Appearance"),
        icon: Icon::Palette,
        description: t!("The interface theme. It does not change agent or provider permissions."),
    },
    Category {
        title: t!("Terminal"),
        icon: Icon::Terminal,
        description: t!("Applies to all terminals, open or new."),
    },
    Category {
        title: t!("Sessions"),
        icon: Icon::Windows,
        description: t!("What happens to your terminals when you close the window or log out."),
    },
    Category {
        title: t!("About"),
        icon: Icon::Info,
        description: t!("Version and platform."),
    },
];

/// The section being read: the last one whose top passed a line near the top of the view. In the
/// last stretch the line slides down to the bottom, so the short sections at the end get their turn.
fn section_at(tops: &[f64], value: f64, page: f64, upper: f64) -> usize {
    let most = (upper - page).max(0.0);
    let last = page.min(most);
    let left = most - value;
    let slide = if last > 0.0 && left < last { page * (1.0 - left / last) } else { 0.0 };
    tops.iter().rposition(|top| *top <= value + 24.0 + slide).unwrap_or(0)
}

/// The title and line of text that open a section.
pub(super) fn heading(title: &str, description: Option<&str>) -> gtk::Box {
    let heading = vertical(3);
    heading.add_css_class("settings-heading");
    let title = label(&tr(title), "settings-title");
    title.set_accessible_role(gtk::AccessibleRole::Heading);
    title.update_property(&[gtk::accessible::Property::Level(1)]);
    heading.append(&title);
    if let Some(description) = description {
        heading.append(&label(&tr(description), "hint"));
    }
    heading
}

type Open = Box<dyn Fn() -> gtk::Widget>;

/// Every section one under the other, and the list that goes to each and marks the one in view.
/// The buttons of `rail` and the children of `list` go in the same order.
struct Index {
    rail: gtk::Box,
    list: gtk::Box,
    view: gtk::ScrolledWindow,
    /// The section gone to: it stays marked, and in place while others load, until they scroll.
    held: Cell<Option<usize>>,
    moving: Cell<bool>,
    /// Sections other screens bring, made anew each time Settings is shown.
    brought: RefCell<Vec<(gtk::Box, Open)>>,
}

impl Index {
    fn new() -> Rc<Self> {
        let rail = vertical(2);
        rail.add_css_class("settings-index");
        let list = vertical(0);
        list.add_css_class("settings-list");
        let view = scroll(&list);
        let index = Rc::new(Self {
            rail, list, view, held: Cell::new(Some(0)), moving: Cell::new(false), brought: RefCell::default(),
        });
        let position = index.view.vadjustment();
        position.connect_value_changed({
            let index = Rc::downgrade(&index);
            move |_| {
                if let Some(index) = index.upgrade() && !index.moving.get() {
                    index.held.set(None);
                    index.mark(index.current());
                }
            }
        });
        // A section above grew or shrank: once it has its place, go back to the one gone to.
        position.connect_changed({
            let index = Rc::downgrade(&index);
            move |_| {
                let index = index.clone();
                glib::idle_add_local_once(move || {
                    if let Some(index) = index.upgrade() && let Some(held) = index.held.get() {
                        index.go(held);
                    }
                });
            }
        });
        index
    }

    fn tops(&self) -> Vec<f64> {
        children(&self.list)
            .filter_map(|section| section.compute_bounds(&self.list))
            .map(|bounds| f64::from(bounds.y()))
            .collect()
    }

    fn current(&self) -> usize {
        let position = self.view.vadjustment();
        section_at(&self.tops(), position.value(), position.page_size(), position.upper())
    }

    fn mark(&self, section: usize) {
        if let Some(button) = children(&self.rail).nth(section).and_downcast::<gtk::ToggleButton>() {
            button.set_active(true);
        }
    }

    fn go(&self, section: usize) {
        self.held.set(Some(section));
        self.mark(section);
        if let Some(top) = self.tops().get(section) {
            self.moving.set(true);
            self.view.vadjustment().set_value(*top);
            self.moving.set(false);
        }
    }

    /// Puts a section and its button at the end, or above About, the last one.
    fn add(self: &Rc<Self>, icon: Icon, title: &str, section: &gtk::Box, above_last: bool) {
        let button = gtk::ToggleButton::new();
        let row = horizontal(10);
        row.append(&icons::widget(icon, 18));
        row.append(&single_line(&tr(title), ""));
        button.set_child(Some(&row));
        button.update_property(&[gtk::accessible::Property::Label(&tr(title))]);
        if let Some(first) = self.rail.first_child().and_downcast::<gtk::ToggleButton>() {
            button.set_group(Some(&first));
        }
        let place = |parent: &gtk::Box, child: &gtk::Widget| {
            let last = parent.last_child();
            let after = if above_last { last.and_then(|last| last.prev_sibling()) } else { last };
            parent.insert_child_after(child, after.as_ref());
        };
        place(&self.rail, button.upcast_ref());
        place(&self.list, section.upcast_ref());
        button.connect_clicked({
            let index = Rc::downgrade(self);
            move |button| {
                let Some(index) = index.upgrade() else { return };
                if let Some(section) = children(&index.rail).position(|child| child == *button) {
                    index.go(section);
                }
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(|keys, key, _, _| {
            let (Some(button), Some(rail)) = (keys.widget(), keys.widget().and_then(|w| w.parent())) else {
                return glib::Propagation::Proceed;
            };
            let next = match key {
                gdk::Key::Up | gdk::Key::KP_Up => button.prev_sibling().or_else(|| rail.last_child()),
                gdk::Key::Down | gdk::Key::KP_Down => button.next_sibling().or_else(|| rail.first_child()),
                _ => return glib::Propagation::Proceed,
            };
            if let Some(next) = next.and_downcast::<gtk::ToggleButton>() {
                next.grab_focus();
                next.emit_clicked();
            }
            glib::Propagation::Stop
        });
        button.add_controller(keys);
    }

    fn show(&self) {
        for (slot, open) in &*self.brought.borrow() {
            clear(slot);
            slot.append(&open());
        }
        self.go(0);
    }
}

fn children(parent: &gtk::Box) -> impl Iterator<Item = gtk::Widget> {
    std::iter::successors(parent.first_child(), |child| child.next_sibling())
}

fn category_panel(index: &Rc<Index>, category: &Category) -> gtk::Box {
    let panel = vertical(0);
    panel.add_css_class("settings-panel");
    panel.append(&heading(category.title, Some(category.description)));
    index.add(category.icon, category.title, &panel, false);
    panel
}

pub(super) fn field(
    parent: &gtk::Box,
    name: &str,
    control: &impl IsA<gtk::Widget>,
    hint: Option<&str>,
) -> gtk::Box {
    let row = horizontal(24);
    row.add_css_class("row");
    let copy = vertical(3);
    copy.set_hexpand(true);
    copy.set_valign(gtk::Align::Center);
    let caption = label(&tr(name), "lbl");
    let control = control.as_ref();
    caption.set_mnemonic_widget(Some(control));
    control.update_relation(&[gtk::accessible::Relation::LabelledBy(&[
        caption.upcast_ref(),
    ])]);
    copy.append(&caption);
    if let Some(hint) = hint {
        let hint = label(hint, "hint");
        control.update_relation(&[gtk::accessible::Relation::DescribedBy(&[hint.upcast_ref()])]);
        copy.append(&hint);
    }
    let slot = horizontal(0);
    slot.set_hexpand(false);
    slot.set_valign(gtk::Align::Center);
    slot.append(control);
    row.append(&copy);
    row.append(&slot);
    parent.append(&row);
    slot
}

fn dropdown(texts: &[String]) -> gtk::DropDown {
    let words = texts.iter().map(String::as_str).collect::<Vec<_>>();
    let result = gtk::DropDown::from_strings(&words);
    result.set_size_request(176, -1);
    result.set_hexpand(true);
    result
}

pub(super) fn theme_label(theme: Theme) -> &'static str {
    match theme {
        Theme::Dark => t!("Dark"),
        Theme::Light => t!("Light"),
        Theme::HighContrast => t!("High contrast"),
        Theme::CatppuccinMocha => t!("Catppuccin Mocha"),
        Theme::Dracula => t!("Dracula"),
        Theme::GruvboxDark => t!("Gruvbox Dark"),
        Theme::Monokai => t!("Monokai"),
        Theme::Nord => t!("Nord"),
        Theme::RosePine => t!("Rosé Pine"),
        Theme::SolarizedLight => t!("Solarized Light"),
        Theme::TokyoNight => t!("Tokyo Night"),
    }
}

const LANGUAGES: [Language; 2] = [Language::En, Language::Es];
const CURSORS: [CursorStyle; 3] = [CursorStyle::Block, CursorStyle::Bar, CursorStyle::Underline];

struct Controls {
    theme: gtk::DropDown,
    language: gtk::DropDown,
    landing: gtk::DropDown,
    font: gtk::DropDown,
    history: gtk::DropDown,
    cursor: gtk::DropDown,
    blink: gtk::Switch,
    history_values: Vec<u32>,
    fonts: Vec<u8>,
}

impl Controls {
    fn show(&self, values: Values) {
        fn select<T: PartialEq>(dropdown: &gtk::DropDown, choices: &[T], value: T) {
            dropdown.set_selected(
                choices
                    .iter()
                    .position(|choice| *choice == value)
                    .expect("offered value") as u32,
            );
        }
        let p = values.shared;
        select(&self.theme, &crate::theme::ALL, p.interface.theme);
        select(&self.language, &LANGUAGES, p.interface.language);
        select(&self.landing, &Landing::ALL, values.landing);
        select(&self.font, &self.fonts, p.terminal.font_size);
        select(&self.history, &self.history_values, p.terminal.scrollback);
        select(&self.cursor, &CURSORS, p.terminal.cursor_style);
        self.blink.set_active(p.terminal.cursor_blink);
    }
}

fn lines_label(lines: u32) -> String {
    let count = if lines < 1000 {
        lines.to_string()
    } else {
        let separator = if lang() == Lang::Es { "." } else { "," };
        format!("{}{separator}{:03}", lines / 1000, lines % 1000)
    };
    trf("{count} lines", &[("count", &count)])
}

struct Page {
    service: SettingsService,
    values: Cell<Values>,
    storage: Cell<Storage>,
    saved: Cell<bool>,
    saving: Cell<bool>,
    controls: Controls,
    editors: [gtk::Box; 3],
    status: gtk::Label,
    notice: gtk::Label,
    failure: gtk::Label,
    reset: gtk::Button,
    apply: Box<dyn Fn(Preferences)>,
}

impl Page {
    fn display(&self, storage: Storage, saved: bool) {
        self.storage.set(storage);
        self.saved.set(saved);
        self.controls.show(self.values.get());
        let storage_notice = notice(storage);
        let summary = storage_notice.map_or_else(
            || status(storage, self.values.get(), saved),
            |(title, _)| title,
        );
        self.status.set_text(&tr(summary));
        let message = storage_notice.map(|(title, text)| format!("{}. {}", tr(title), tr(text)));
        self.notice.set_visible(message.is_some());
        self.notice.set_text(message.as_deref().unwrap_or_default());
        if storage == Storage::Unavailable {
            self.notice.add_css_class("settings-error");
        } else {
            self.notice.remove_css_class("settings-error");
        }
        self.editable(storage != Storage::Newer, true);
    }

    /// Takes what the file holds now, if another process changed it.
    fn reread(self: &Rc<Self>) {
        if self.saving.get() {
            let page = Rc::downgrade(self);
            glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || if let Some(page) = page.upgrade() { page.reread() });
            return;
        }
        let view = self.service.reload();
        let mut values = self.values.get();
        if values.shared == view.preferences && self.storage.get() == view.storage {
            return;
        }
        values.shared = view.preferences;
        // The controls that move here are not the owner asking for a change.
        self.saving.set(true);
        self.values.set(values);
        (self.apply)(view.preferences);
        self.display(view.storage, preferences_file_exists());
        self.saving.set(false);
    }

    fn editable(&self, edit: bool, reset: bool) {
        for fields in &self.editors {
            fields.set_sensitive(edit);
        }
        self.reset.set_sensitive(reset);
    }

    fn show_failure(&self, error: SettingsFailure) {
        let text = tr(failure_text(error));
        self.status.set_text(&text);
        self.failure.set_text(&text);
        self.failure.set_visible(true);
    }

    fn request(self: &Rc<Self>, change: Change) {
        if self.saving.replace(true) {
            return;
        }
        let current = self.values.get();
        let previous_storage = self.storage.get();
        let previously_saved = self.saved.get();
        let next = current.change(change);
        self.failure.set_visible(false);
        self.status.set_text(&tr("Saving…"));
        self.editable(false, false);
        let service = self.service.clone();
        let page = self.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                match persist(&service, current, change) {
                    Ok(view) => Ok((view, preferences_file_exists())),
                    Err(error) => Err((error, Snapshot::load(&service))),
                }
            }).await;
            match result {
                Ok(Ok((view, saved))) => {
                    page.values.set(Values {
                        shared: view.preferences,
                        landing: next.landing,
                    });
                    (page.apply)(view.preferences);
                    page.display(view.storage, saved);
                }
                Ok(Err((error, snapshot))) => {
                    page.values.set(snapshot.values);
                    page.display(snapshot.view.storage, snapshot.saved);
                    page.show_failure(error);
                }
                Err(_) => {
                    page.display(previous_storage, previously_saved);
                    page.show_failure(SettingsFailure::Internal);
                }
            }
            page.saving.set(false);
        });
    }
}

fn connect_choice<T: Copy + 'static>(
    control: &gtk::DropDown,
    page: &Rc<Page>,
    options: Vec<T>,
    change: fn(T) -> Change,
) {
    let page = Rc::downgrade(page);
    control.connect_selected_notify(move |control| {
        if let Some(page) = page.upgrade()
            && !page.saving.get()
            && let Some(&value) = options.get(control.selected() as usize)
        {
            page.request(change(value));
        }
    });
}

pub(super) fn build(
    window: &gtk::ApplicationWindow,
    service: SettingsService,
    snapshot: Snapshot,
    host: Option<Host>,
    apply: impl Fn(Preferences) + 'static,
) -> (gtk::Box, Landing, Sections) {
    let Snapshot { view, values, saved } = snapshot;
    let root = horizontal(0);
    let content = vertical(0);
    content.set_hexpand(true);
    let notice = label("", "settings-notice");
    content.append(&notice);
    let failure = label("", "settings-notice");
    failure.add_css_class("settings-error");
    failure.set_visible(false);
    content.append(&failure);

    let index = Index::new();
    let [general, appearance, terminal, sessions, about] =
        CATEGORIES.each_ref().map(|category| category_panel(&index, category));
    root.add_css_class("settings-view");
    // What a change did is told here: the list stays in sight wherever the page is.
    let status = label("", "hint");
    status.add_css_class("settings-status");
    let side = vertical(0);
    side.add_css_class("settings-side");
    side.append(&label(&tr("Settings"), "settings-side-title"));
    side.append(&scroll(&index.rail));
    side.append(&status);
    root.append(&side);
    content.append(&index.view);
    root.append(&content);
    let sections = Sections(index.clone());
    root.connect_map(move |_| index.show());

    let general_fields = vertical(0);
    general.append(&general_fields);
    let appearance_fields = vertical(0);
    appearance.append(&appearance_fields);
    let terminal_fields = vertical(0);
    terminal.append(&terminal_fields);
    let widths = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);

    let language = dropdown(&["English".into(), "Español".into()]);
    let landing = dropdown(&Landing::ALL.map(|page| tr(page.label())));
    let language_note = format!(
        "{} {}",
        tr(
            "The language of Wyss Console itself. What an agent, a provider or the system writes is shown as it arrives."
        ),
        tr("Reopen Wyss Console to apply the new language."),
    );
    widths.add_widget(&field(
        &general_fields,
        t!("Language"),
        &language,
        Some(&language_note),
    ));
    widths.add_widget(&field(
        &general_fields,
        t!("Open on"),
        &landing,
        Some(&tr("The view shown when Wyss Console starts.")),
    ));

    let theme = dropdown(&crate::theme::ALL.map(|theme| tr(theme_label(theme))));
    widths.add_widget(&field(
        &appearance_fields,
        t!("Color theme"),
        &theme,
        Some(&tr(
            "Changes appearance only. It does not change provider or approval permissions.",
        )),
    ));

    let fonts = FONT_SIZE.collect::<Vec<_>>();
    let font = dropdown(
        &fonts
            .iter()
            .map(|size| format!("{size} px"))
            .collect::<Vec<_>>(),
    );
    let mut history_values = vec![
        1000,
        2000,
        5000,
        10_000,
        20_000,
        50_000,
        values.shared.terminal.scrollback,
    ];
    history_values.sort_unstable();
    history_values.dedup();
    let history = dropdown(
        &history_values
            .iter()
            .copied()
            .map(lines_label)
            .collect::<Vec<_>>(),
    );
    let cursor = dropdown(&[tr("Block"), tr("Bar"), tr("Underline")]);
    let blink = gtk::Switch::new();
    blink.set_halign(gtk::Align::End);
    blink.add_css_class("sw");
    widths.add_widget(&field(&terminal_fields, t!("Font size"), &font, None));
    widths.add_widget(&field(
        &terminal_fields,
        t!("History kept"),
        &history,
        Some(&tr(
            "How far back each terminal can scroll. Larger values use more memory.",
        )),
    ));
    widths.add_widget(&field(&terminal_fields, t!("Cursor"), &cursor, None));
    field(&terminal_fields, t!("Blinking cursor"), &blink, None);

    if let Some(host) = host.clone() {
        build_host_stop(&general, window, host);
    }

    let lifecycle_input = Cell::new(Some(host));
    sessions.connect_map(move |panel| {
        if let Some(host) = lifecycle_input.take() {
            build_lifecycle(panel, host);
        }
    });

    let facts_widths = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
    let platform = format!("{} ({})", if cfg!(windows) { tr("Windows") } else { tr("Linux") }, std::env::consts::ARCH);
    for (name, value) in [
        (
            "Wyss Console",
            trf("Version {version}", &[("version", view.about.version)]),
        ),
        (
            t!("Build"),
            view.about
                .revision
                .map_or_else(|| tr("Not available"), str::to_owned),
        ),
        (t!("Platform"), platform),
    ] {
        let value = label(&value, "settings-value");
        value.set_selectable(true);
        value.set_max_width_chars(24);
        facts_widths.add_widget(&field(&about, name, &value, None));
    }
    crate::updates::build(&about, view.about.version);

    let reset = button(t!("Reset preferences…"), "danger");
    reset.set_halign(gtk::Align::Start);
    let reset_section = vertical(3);
    reset_section.add_css_class("settings-reset");
    reset_section.append(&label(&tr("Reset"), "lbl"));
    let reset_hint = label(
        &tr("Restores the defaults of General, Appearance and Terminal. Nothing else is deleted."),
        "hint",
    );
    reset.update_relation(&[gtk::accessible::Relation::DescribedBy(&[reset_hint.upcast_ref()])]);
    reset_section.append(&reset_hint);
    reset_section.append(&reset);
    about.append(&reset_section);

    let page = Rc::new(Page {
        service,
        values: Cell::new(values),
        storage: Cell::new(view.storage),
        saved: Cell::new(saved),
        saving: Cell::new(false),
        controls: Controls {
            theme,
            language,
            landing,
            font,
            history,
            cursor,
            blink,
            history_values,
            fonts,
        },
        editors: [general_fields, appearance_fields, terminal_fields],
        status,
        notice,
        failure,
        reset: reset.clone(),
        apply: Box::new(apply),
    });
    page.display(view.storage, saved);
    let c = &page.controls;
    connect_choice(&c.theme, &page, crate::theme::ALL.to_vec(), Change::Theme);
    connect_choice(&c.language, &page, LANGUAGES.to_vec(), Change::Language);
    connect_choice(&c.landing, &page, Landing::ALL.to_vec(), Change::Landing);
    connect_choice(&c.font, &page, c.fonts.clone(), Change::Font);
    connect_choice(&c.history, &page, c.history_values.clone(), Change::History);
    connect_choice(&c.cursor, &page, CURSORS.to_vec(), Change::Cursor);
    c.blink.connect_active_notify({
        let page = Rc::downgrade(&page);
        move |control| {
            if let Some(page) = page.upgrade()
                && !page.saving.get()
            {
                page.request(Change::Blink(control.is_active()));
            }
        }
    });
    // Keep the page alive at the root; control handlers hold only weak references.
    reset.connect_clicked({
        let page = Rc::downgrade(&page);
        let window = window.downgrade();
        move |_| {
            let (Some(window), Some(page)) = (window.upgrade(), page.upgrade()) else { return };
            let dialog = gtk::AlertDialog::builder()
                .modal(true)
                .message(tr("Reset all preferences to their defaults?"))
                .detail(tr("Your sessions, history, approvals, workspaces and Codex login are not touched."))
                .buttons([tr("Cancel"), tr("Reset preferences")])
                .default_button(0)
                .cancel_button(0)
                .build();
            dialog.choose(Some(&window), gio::Cancellable::NONE, move |answer| {
                if answer == Ok(1) {
                    page.request(Change::Reset);
                }
            });
        }
    });
    let monitor = crate::prefs::path().and_then(|path| gio::File::for_path(path).monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE).ok());
    if let Some(monitor) = &monitor {
        let page = Rc::downgrade(&page);
        monitor.connect_changed(move |_, _, _, _| if let Some(page) = page.upgrade() { page.reread() });
    }
    root.connect_destroy(move |_| {
        let _ = (&page, &monitor);
    });
    (root, values.landing, sections)
}

/// Lets other screens add their own section to Settings, above About.
pub(super) struct Sections(Rc<Index>);

impl Sections {
    /// `open` runs each time Settings is shown and returns the section, without a scroll of its own.
    pub(super) fn add(&self, icon: Icon, title: &'static str, open: impl Fn() -> gtk::Widget + 'static) {
        let slot = vertical(0);
        self.0.add(icon, title, &slot, true);
        self.0.brought.borrow_mut().push((slot, Box::new(open)));
    }
}

/// Stops the terminal host, which closes every terminal, and then this window: the next start
/// brings up the installed host. Works on any older host: `shutdown` has always been there.
fn build_host_stop(panel: &gtk::Box, window: &gtk::ApplicationWindow, host: Host) {
    let section = vertical(3);
    section.add_css_class("settings-reset");
    section.append(&label(&tr("Terminal host"), "lbl"));
    let hint = label(&tr("Closes every terminal and this window. Use it after an update."), "hint");
    section.append(&hint);
    let stop = button(t!("Close sessions and host…"), "danger");
    stop.set_halign(gtk::Align::Start);
    stop.update_relation(&[gtk::accessible::Relation::DescribedBy(&[hint.upcast_ref()])]);
    section.append(&stop);
    let failure = label("", "settings-notice");
    failure.add_css_class("settings-error");
    failure.set_visible(false);
    section.append(&failure);
    panel.append(&section);

    let window = window.downgrade();
    stop.connect_clicked(move |_| {
        let Some(window) = window.upgrade() else { return };
        let dialog = gtk::AlertDialog::builder()
            .modal(true)
            .message(tr("Close every session and stop the host?"))
            .detail(tr("Running agents and commands stop. Open Wyss Console again to continue."))
            .buttons([tr("Cancel"), tr("Close sessions and host")])
            .default_button(0)
            .cancel_button(0)
            .build();
        let (host, failure, parent) = (host.clone(), failure.clone(), window.clone());
        dialog.choose(Some(&window), gio::Cancellable::NONE, move |answer| {
            if answer != Ok(1) {
                return;
            }
            glib::spawn_future_local(async move {
                match gio::spawn_blocking(move || host.call("shutdown", serde_json::json!({}))).await {
                    Ok(Ok(_)) => parent.close(),
                    _ => {
                        failure.set_text(&tr("The host could not be stopped."));
                        failure.set_visible(true);
                    }
                }
            });
        });
    });
}

fn build_lifecycle(panel: &gtk::Box, host: Option<Host>) {
    use wyss_console::host::persistence::{here, to_json};

    panel.append(&label(&tr("Terminals after the window closes"), "lbl"));
    let note = label(&tr("Reading…"), "hint");
    note.add_css_class("settings-lifecycle-note");
    panel.append(&note);
    let table = gtk::Grid::builder()
        .column_spacing(10)
        .row_spacing(0)
        .build();
    panel.append(&table);
    let uses_host = host.is_some();
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || {
            if let Some(host) = host {
                return host
                    .call_timeout(
                        "host_persistence",
                        serde_json::json!({}),
                        std::time::Duration::from_secs(2),
                    )
                    .ok();
            }
            Some(to_json(&here()))
        })
        .await
        .ok()
        .flatten();
        let Some(mut result) = result else {
            note.set_text(&tr(t!("The host status could not be read.")));
            return;
        };
        let Some(events) = result["events"].as_array_mut() else {
            note.set_text(&tr(t!("The host status could not be read.")));
            return;
        };
        if uses_host {
            note.set_text(&tr("Your terminals belong to a host process, not to this window. Closing the window does not stop them; this is what happens in the other cases on this machine."));
        } else {
            note.set_text(&tr(
                "This window owns the local terminals. Closing it closes their PTYs.",
            ));
            for row in events.iter_mut() {
                match row["id"].as_str().unwrap_or_default() {
                    "window_close" => {
                        row["outcome"] = "ends".into();
                        row["basis"] = t!(
                            "This window owns the local terminals. Closing it closes their PTYs."
                        )
                        .into();
                    }
                    "window_detach" | "host_crash" => row["id"] = serde_json::Value::Null,
                    _ => {}
                }
            }
        };
        for (column, title) in [tr("When"), tr("Terminals"), tr("Why")]
            .into_iter()
            .enumerate()
        {
            table.attach(
                &label(&title, "settings-table-heading"),
                column as i32,
                0,
                1,
                1,
            );
        }
        for (index, event) in events
            .iter()
            .filter(|event| event["id"].is_string())
            .enumerate()
        {
            let title = match event["id"].as_str().unwrap_or_default() {
                "window_close" => t!("Closing this window"),
                "window_detach" => t!("Leaving a terminal (detach)"),
                "screen_lock" => t!("Locking the screen"),
                "logout" => t!("Signing out"),
                "logout_with_lingering" => t!("Logging out, lingering on"),
                "logout_without_lingering" => t!("Logging out, lingering off"),
                "suspend_resume" => t!("Suspend and resume"),
                "host_crash" => t!("The host stopping or crashing"),
                "reboot_or_power_off" => t!("Reboot or power-off"),
                _ => continue,
            };
            let outcome = match event["outcome"].as_str() {
                Some("survives") => t!("Keeps running"),
                Some("ends") => t!("Ends"),
                _ => t!("Not certain here"),
            };
            let basis = event["basis"].as_str().unwrap_or_default();
            for (column, text) in [title, outcome, basis].into_iter().enumerate() {
                let cell = label(&tr(text), "settings-table-cell");
                cell.set_yalign(0.0);
                cell.set_hexpand(column == 2);
                cell.set_max_width_chars(if column == 2 { 32 } else { 15 });
                table.attach(&cell, column as i32, index as i32 + 1, 1, 1);
            }
        }
    });
}

// The host supplies these sentences. Mark them so the generator includes their dictionary entries.
const _: &[&str] = &[
    t!(
        "The host is a separate process with a group of its own; closing the window signals nothing in it."
    ),
    t!("A window that leaves detaches its terminals; the host closes none of them."),
    t!("Locking the screen keeps the session and changes no process."),
    t!("Windows ends every program of the account when it signs out."),
    t!("With lingering the user's manager keeps running after the last session ends."),
    t!(
        "Without lingering the user's manager stops with the last session, and what runs inside it stops too."
    ),
    t!(
        "Suspend freezes processes and resume continues them; programs that watch a clock or a network see the gap."
    ),
    t!(
        "The host owns every terminal's PTY: when it stops, they close. Nothing relaunches a command."
    ),
    t!(
        "No process survives a reboot or a loss of power, and nothing is started again by itself afterwards."
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use wyss_console::settings::{EventFilter, LandingPage};

    #[test]
    fn the_marked_section_follows_the_scroll_down_to_the_short_last_ones() {
        assert_eq!(
            CATEGORIES.each_ref().map(|category| category.title),
            ["General", "Appearance", "Terminal", "Sessions", "About"]
        );
        // Three tall sections and two short ones: 2000 high seen through 600.
        let tops = [0.0, 500.0, 1100.0, 1700.0, 1850.0];
        let at = |value| section_at(&tops, value, 600.0, 2000.0);
        assert_eq!([at(0.0), at(470.0), at(500.0)], [0, 0, 1]);
        assert_eq!(at(1400.0), 4, "the end marks the last one, whose top never reaches the top");
        let seen: std::collections::BTreeSet<_> = (0..=1400).map(|value| at(f64::from(value))).collect();
        assert_eq!(seen.len(), tops.len(), "scrolling passes through every section");
        assert_eq!(section_at(&tops, 0.0, 2500.0, 2500.0), 0, "everything fits");
    }

    #[test]
    fn general_uses_the_specified_storage_copy() {
        use crate::i18n::translate;

        let values = Values {
            shared: Preferences::default(),
            landing: Landing::Console,
        };
        assert_eq!(
            translate(Lang::Es, status(Storage::Ready, values, true)),
            "Guardado en esta computadora"
        );
        assert_eq!(
            translate(Lang::Es, status(Storage::Ready, values, false)),
            "Valores por defecto"
        );
    }

    #[test]
    fn settings_round_trip_preserves_saved_landing_and_event_preferences() {
        let mut shared = Preferences::default();
        shared.interface.landing_page = LandingPage::Sessions;
        shared.events.default_filter = EventFilter::Security;
        let initial = Values {
            shared,
            landing: Landing::Console,
        };
        let updated = [
            Change::Theme(AppearanceTheme::HighContrast),
            Change::Language(Language::Es),
            Change::Landing(Landing::Workspace),
            Change::Font(24),
            Change::History(2000),
            Change::Cursor(CursorStyle::Underline),
            Change::Blink(true),
        ]
        .into_iter()
        .fold(initial, Values::change);
        let decoded: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&updated.shared).unwrap()).unwrap();
        assert_eq!(decoded, updated.shared);
        assert_eq!(decoded.interface.landing_page, LandingPage::Sessions);
        assert_eq!(decoded.events, shared.events);
        assert_eq!(appearance(decoded), Theme::HighContrast);
        assert_eq!(language(decoded), Lang::Es);
        assert_eq!(updated.landing.name(), "workspace");
        assert_eq!(
            decoded.terminal,
            wyss_console::settings::Terminal {
                font_size: 24,
                scrollback: 2000,
                cursor_style: CursorStyle::Underline,
                cursor_blink: true,
            }
        );
        assert_eq!(
            updated.change(Change::Reset),
            Values {
                shared: Preferences::default(),
                landing: Landing::Console
            }
        );
    }

    #[test]
    fn round_trip_and_reset() {
        crate::personalization_round_trip("settings", "settings::tests::isolated_store_child");
    }

    #[test]
    fn isolated_store_child() {
        let Some(root) = crate::personalization_child_root("settings") else {
            return;
        };
        let config = root.join("config");
        assert_eq!(
            std::env::var_os("XDG_CONFIG_HOME").as_deref(),
            Some(config.as_os_str())
        );
        let service = SettingsService::from_environment();
        let view = service.read();
        let mut current = Values::new(view.preferences, view.storage);
        for change in [
            Change::Theme(AppearanceTheme::Light),
            Change::Language(Language::Es),
            Change::Landing(Landing::Personalization),
            Change::Font(22),
            Change::History(2000),
            Change::Cursor(CursorStyle::Bar),
            Change::Blink(true),
        ] {
            persist(&service, current, change).unwrap_or_else(|error| {
                let owners = config
                    .ancestors()
                    .filter_map(|path| {
                        nix::port::fs::lmeta(path)
                            .ok()
                            .map(|meta| (path, meta.uid()))
                    })
                    .collect::<Vec<_>>();
                panic!("{change:?}: {error:?}; config ancestry owners: {owners:?}");
            });
            current = current.change(change);
        }
        let file = config.join("wyss-console/preferences.json");
        let json: Preferences = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(json, current.shared);
        let reopened = SettingsService::from_environment().read();
        assert_eq!(Values::new(reopened.preferences, reopened.storage), current);
        // A phone changes one of them from another process, and this one finds out.
        let other = SettingsService::from_environment();
        let answer = change_from_phone(&other, "theme", "nord").unwrap().unwrap();
        assert_eq!(answer[0]["value"], "nord");
        assert_eq!((answer[1]["value"].as_str(), answer[2]["value"].as_str(), answer[3]["value"].as_str()), (Some("22"), Some("bar"), Some("es")));
        assert_eq!(service.read().preferences.interface.theme, AppearanceTheme::Light);
        current = current.change(Change::Theme(AppearanceTheme::Nord));
        // Before it finds out, it changes another one: both stay.
        change_from_phone(&other, "theme", "dracula").unwrap().unwrap();
        let both = persist(&service, current, Change::Font(18)).unwrap().preferences;
        assert_eq!((both.interface.theme, both.terminal.font_size), (AppearanceTheme::Dracula, 18));
        current = Values { shared: both, ..current };
        assert_eq!(service.reload().preferences, current.shared);
        // Half written, it is neither moved nor taken, and what is not a change touches nothing.
        let whole = std::fs::read(&file).unwrap();
        std::fs::write(&file, &whole[..20]).unwrap();
        assert_eq!(service.reload().preferences, current.shared);
        assert!(change_from_phone(&SettingsService::glance(), "font", "99").is_none());
        assert_eq!(std::fs::read(&file).unwrap(), &whole[..20]);
        std::fs::write(&file, &whole).unwrap();
        for (name, value) in [("theme", "nope"), ("font", "99"), ("font", "-1"), ("scrollback", "1"), ("reset", "")] {
            assert!(change_from_phone(&other, name, value).is_none(), "{name} {value}");
        }
        assert_eq!(service.reload().preferences, current.shared);
        let reset = persist(&service, current, Change::Reset).unwrap();
        assert_eq!(reset.preferences, Preferences::default());
        assert!(!file.exists());
        assert!(!landing_path().unwrap().exists());
        assert_eq!(
            SettingsService::from_environment().read().preferences,
            reset.preferences
        );
    }

    #[test]
    fn unavailable_storage_refuses_changes() {
        let service = SettingsService::open(None);
        let view = service.read();
        let current = Values {
            shared: view.preferences,
            landing: Landing::Console,
        };
        assert_eq!(view.storage, Storage::Unavailable);
        assert_eq!(
            persist(&service, current, Change::Font(20)),
            Err(SettingsFailure::NotSaved)
        );
        assert_eq!(
            persist(&service, current, Change::Landing(Landing::Workspace)),
            Err(SettingsFailure::NotSaved)
        );
        assert_eq!(service.read().preferences, current.shared);
    }
}
