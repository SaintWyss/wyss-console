use std::{
    cell::RefCell,
    rc::Rc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use gtk::{gio, glib, prelude::*};
use wyss_console::{
    agentconfig::{Bounds, Environment, inventory},
    agentconfig::guide::{self, Guide, GuideBody, GuideEntry},
    arsenal::{
        self,
        data::{self, Arsenal, Item, OrderFile, THEMES},
        order::{self, ClaudeRunner, Failure as OrderFailure},
        pinned,
        store::Incoming,
        sync::{self, Status},
    },
};
use std::{collections::{BTreeMap, BTreeSet}, path::PathBuf, sync::{Arc, atomic::AtomicBool}};

use super::{
    library::{self, Decided, Library},
    model::{self, SyncMark, TOOLS},
};
use crate::{
    i18n::{self, Lang, tr, trf},
    personalization::{button, clear, horizontal, label, scroll, single_line, timing, vertical},
    t,
};

/// Lo que la pestaña muestra: si vuelve igual, no se dibuja de nuevo.
#[derive(PartialEq)]
struct Shown {
    arsenal: Arsenal,
    library: Option<(usize, BTreeSet<String>)>,
    incoming: Vec<Incoming>,
    has_order: bool,
    spanish: bool,
}

thread_local! {
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
}

struct Data {
    device: String,
    incoming: Vec<Incoming>,
    library: Option<Library>,
    arsenal: Arsenal,
    guide: Option<(Guide, guide::Places)>,
    order_directory: Option<PathBuf>,
    has_order: bool,
}

impl Data {
    fn load() -> Self {
        let started = Instant::now();
        let store = arsenal::open_read_only();
        // Las tres lecturas de disco van a la vez: son casi todo lo que tarda en abrir.
        let (library, entries, off) = std::thread::scope(|scope| {
            let guide = scope.spawn(guide::scan_process);
            let off = scope.spawn(order::scan_off);
            let library = Library::scan(store.as_ref().ok());
            (library, guide.join().ok().flatten(), off.join().unwrap_or_default())
        });
        // A library not yet at the version that holds received changes holds none.
        let incoming = store
            .as_ref()
            .ok()
            .and_then(|store| sync::incoming(store).ok())
            .unwrap_or_default();
        let environment = Environment::from_process(None);
        let inventory = environment
            .as_ref()
            .and_then(|env| inventory(env, Bounds::default()).ok())
            .unwrap_or(wyss_console::agentconfig::Inventory {
                sources: Vec::new(), items: Vec::new(), truncated: false,
            });
        let (arsenal_data, order_directory, has_order) = if let Some((guide, _)) = &entries {
            let empty = OrderFile { version: 1, items: BTreeMap::new() };
            let language = if i18n::lang() == Lang::Es { "es" } else { "en" };
            let base = data::build(guide, &inventory, &guide.sets, &off, &empty, language);
            let directory = arsenal::environment::directory();
            let loaded = directory.as_ref().map(|dir| {
                let installed = base.items.iter().map(|item| item.key.clone()).collect();
                order::read(dir, &installed)
            }).unwrap_or(empty);
            let has = !loaded.items.is_empty();
            (data::build(guide, &inventory, &guide.sets, &off, &loaded, language), directory, has)
        } else {
            (Arsenal { items: Vec::new(), themes: Vec::new() }, arsenal::environment::directory(), false)
        };
        let data = Self {
            device: read_sync().device,
            library,
            guide: entries,
            arsenal: arsenal_data,
            order_directory,
            has_order,
            incoming,
        };
        timing("ars:load", started);
        data
    }

    fn shown(&self) -> Shown {
        Shown {
            arsenal: self.arsenal.clone(),
            library: self.library.as_ref().map(|library| (library.imported, library.eligible.clone())),
            incoming: self.incoming.clone(),
            has_order: self.has_order,
            spanish: i18n::lang() == Lang::Es,
        }
    }
}

fn tool_name(provider: &str) -> &str {
    TOOLS.iter().find(|(id, ..)| *id == provider).map_or(provider, |(_, title, _)| title.rsplit(" · ").next().unwrap_or(title))
}

fn description(entry: &GuideEntry) -> &str {
    if entry.unreadable.is_some() { return i18n::translate(i18n::lang(), t!("Its text could not be read.")); }
    let text = if i18n::lang() == Lang::Es { entry.description_es.as_deref().unwrap_or(&entry.description) } else { &entry.description };
    if text.is_empty() { i18n::translate(i18n::lang(), t!("Its file has no description.")) } else { text }
}

fn explain(body: &gtk::Box, data: &Data, entries: &[usize]) {
    let Some((guide, places)) = &data.guide else { return };
    let tools: Vec<&str> = entries.iter().map(|&index| tool_name(guide.entries[index].tool)).collect();
    body.append(&label(&tools.join(" · "), "hint"));
    let mut shown = BTreeSet::new();
    for &index in entries {
        let text = description(&guide.entries[index]);
        if shown.insert(text.to_owned()) { body.append(&label(text, "")); }
    }
    let item = &guide.entries[entries[0]];
    let location = gtk::Expander::new(Some(&tr("Location")));
    let location_data = vertical(4);
    let mut origins = BTreeSet::new();
    for &index in entries {
        let entry = &guide.entries[index];
        if origins.insert(entry.origin.clone()) { location_data.append(&label(&entry.origin, "source")); }
        if let Some(target) = &entry.linked_to
            && origins.insert(target.clone())
        {
            location_data.append(&label(target, "source"));
        }
    }
    location.set_child(Some(&location_data));
    body.append(&location);
    let instructions = vertical(6);
    instructions.append(&label(&tr("Reading…"), "hint"));
    body.append(&instructions);
    let (id, places) = (item.id.clone(), places.clone());
    let (instructions, location_data) = (instructions.downgrade(), location_data.downgrade());
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || guide::body_process(&places, &id)).await.ok().flatten();
        if let (Some(body), Some(location)) = (instructions.upgrade(), location_data.upgrade()) { show_body(&body, &location, result); }
    });
}

fn attach_popover(button: &gtk::Button, build_content: impl Fn() -> gtk::Box + 'static) {
    let popover = gtk::Popover::new();
    popover.set_parent(button);
    let weak = popover.downgrade();
    button.connect_clicked(move |_| {
        if let Some(popover) = weak.upgrade() {
            if popover.child().is_none() {
                let content = build_content();
                content.add_css_class("popover-content");
                // Wrapping text has almost no minimum width of its own.
                content.set_size_request(360, -1);
                let scroll = gtk::ScrolledWindow::builder()
                    .child(&content)
                    .max_content_height(480)
                    .propagate_natural_height(true)
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .build();
                popover.set_child(Some(&scroll));
            }
            popover.popup();
        }
    });
    let weak = popover.downgrade();
    button.connect_destroy(move |_| {
        if let Some(popover) = weak.upgrade() {
            popover.unparent();
        }
    });
}

fn item_button(data: &Rc<Data>, index: usize, accent: usize, tools_present: usize) -> gtk::Button {
    let item = &data.arsenal.items[index];
    let card = vertical(8);
    card.add_css_class("arsenal-card");
    card.add_css_class(&format!("accent-{accent}"));
    if !item.off.is_empty() { card.add_css_class("off"); }
    let head = horizontal(8);
    let initial = label(&item.name.chars().next().unwrap_or('?').to_uppercase().to_string(), "initial");
    initial.set_size_request(38, 38);
    head.append(&initial);
    let name = single_line(&item.name, "card-name");
    name.set_hexpand(true);
    name.set_max_width_chars(1);
    head.append(&name);
    if item.kind != "skill" {
        let kind = label(&tr(item_kind_label(&item.kind)), "kind-tag");
        kind.set_wrap(false);
        head.append(&kind);
    }
    if tools_present > 1 && item.tools.len() == 1 {
        let tool = tool_name(item.tools.iter().next().map(String::as_str).unwrap_or_default());
        let badge = label(&trf("Only {tool}", &[("tool", tool)]), "badge");
        badge.set_wrap(false);
        head.append(&badge);
    }
    card.append(&head);
    // Where it is switched off is said in words, on the text line so the name stays whole.
    let short = match item.off.iter().next() {
        Some(tool) => format!(
            "{} · {}",
            trf("Off in {tool}", &[("tool", tool_name(tool))]),
            short_description(item)
        ),
        None => short_description(item),
    };
    let summary = label(&short, "card-summary");
    summary.set_lines(2);
    summary.set_wrap(true);
    summary.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
    summary.set_max_width_chars(24);
    summary.set_xalign(0.0);
    card.append(&summary);
    let button = gtk::Button::new();
    button.set_size_request(220, 118);
    button.set_child(Some(&card));
    button.add_css_class("arsenal-item");
    button.update_property(&[gtk::accessible::Property::Label(&format!("{}: {}", item.name, short))]);
    let data = data.clone();
    attach_popover(&button, move || {
        let item = &data.arsenal.items[index];
        let detail = vertical(8);
        detail.append(&label(&item.name, "title"));
        let guide_indices: Vec<usize> = data.guide.as_ref().map(|(guide, _)| guide.entries.iter().enumerate().filter(|(_, entry)| format!("{}/{}", entry.kind, entry.name) == item.key).map(|(index, _)| index).collect()).unwrap_or_default();
        if !guide_indices.is_empty() { explain(&detail, &data, &guide_indices); }
        else {
            detail.append(&label(&short_description(item), ""));
            detail.append(&label(&item.tools.iter().map(|tool| tool_name(tool)).collect::<Vec<_>>().join(" · "), "hint"));
            for origin in &item.origins { detail.append(&label(origin, "source")); }
        }
        detail
    });
    button
}

fn item_kind_label(kind: &str) -> &'static str {
    match kind { "mcp" => t!("MCP"), "agent" => t!("Agent"), "hook" => t!("Hook"), _ => t!("Skill") }
}

fn allowed(item: &Item, tool: Option<&str>) -> bool { tool.is_none_or(|tool| item.tools.contains(tool)) }

fn short_description(item: &Item) -> String {
    item.summary.clone().filter(|text| !text.is_empty()).unwrap_or_else(|| {
        if item.description == "MCP server" { tr("MCP server") } else { item.description.clone() }
    })
}

fn draw_cards(parent: &gtk::Box, data: &Rc<Data>, indices: &[usize], accent: usize, tools_present: usize) {
    if indices.is_empty() { return; }
    let mut packages: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut singles = Vec::new();
    for &index in indices {
        if let Some(package) = &data.arsenal.items[index].package { packages.entry(package.clone()).or_default().push(index); }
        else { singles.push(index); }
    }
    let grid = gtk::FlowBox::builder().max_children_per_line(4).min_children_per_line(1).selection_mode(gtk::SelectionMode::None).column_spacing(14).row_spacing(14).homogeneous(true).build();
    for (name, members) in packages {
        let item = &data.arsenal.items[members[0]];
        let count = if members.len() == 1 && !item.uses.is_empty() { item.uses.len() } else { members.len() };
        let card = vertical(8);
        card.add_css_class("arsenal-card");
        card.add_css_class("package-card");
        card.add_css_class(&format!("accent-{accent}"));
        let head = horizontal(8);
        head.append(&label(&name.chars().next().unwrap_or('?').to_uppercase().to_string(), "initial"));
        let title = single_line(&name, "card-name");
        title.set_hexpand(true);
        title.set_max_width_chars(1);
        head.append(&title);
        let uses = label(&trf("{count} uses ›", &[("count", &count.to_string())]), "use-badge");
        uses.set_wrap(false);
        uses.add_css_class(&format!("accent-{accent}"));
        head.append(&uses);
        card.append(&head);
        let package_description = if members.len() > 1 {
            members.iter().map(|&member| data.arsenal.items[member].name.as_str()).collect::<Vec<_>>().join(" · ")
        } else {
            item.description.clone()
        };
        let summary = label(&package_description, "card-summary");
        summary.set_lines(2);
        summary.set_wrap(true);
        summary.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
    summary.set_max_width_chars(24);
        card.append(&summary);
        let button = gtk::Button::new();
        button.set_size_request(220, 118);
        button.set_child(Some(&card));
        button.add_css_class("arsenal-item");
        button.update_property(&[gtk::accessible::Property::Label(&format!("{name}, {count} uses"))]);
        let data = data.clone();
        let package_name = name.clone();
        let package_members = members.clone();
        attach_popover(&button, move || {
            let detail = vertical(5);
            detail.append(&label(&package_name, "title"));
            if package_members.len() == 1 && !data.arsenal.items[package_members[0]].uses.is_empty() {
                for usage in &data.arsenal.items[package_members[0]].uses { detail.append(&label(usage, "")); }
            } else {
                for &member in &package_members { detail.append(&label(&data.arsenal.items[member].name, "")); }
            }
            detail
        });
        grid.insert(&button, -1);
    }
    for index in singles { grid.insert(&item_button(data, index, accent, tools_present), -1); }
    parent.append(&grid);
}

fn fold(parent: &gtk::Box, title: &str, names: &str, class: &str) -> gtk::Box {
    let head = horizontal(12);
    head.append(&single_line(title, "fold-title"));
    let detail = label(names, "hint");
    detail.set_hexpand(true);
    detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
    head.append(&detail);
    let control = gtk::Expander::builder().label_widget(&head).expanded(false).build();
    control.add_css_class(class);
    let content = vertical(8);
    content.add_css_class("fold-content");
    control.set_child(Some(&content));
    parent.append(&control);
    content
}

type Selection = Rc<RefCell<(Option<String>, Option<String>)>>;

fn fill(content: &gtk::Box, data: &Rc<Data>, selection: &Selection) {
    clear(content);
    let Some((guide, _)) = &data.guide else { content.append(&label(&tr("The skills on disk could not be read."), "notice")); return; };
    if guide.truncated { content.append(&label(&tr("A folder holds more than is read: the lists are incomplete."), "notice")); }
    let (selected_theme, selected_tool) = selection.borrow().clone();
    let tools_present = data.arsenal.items.iter().flat_map(|item| item.tools.iter()).collect::<BTreeSet<_>>().len();
    for theme in data.arsenal.themes.iter().filter(|theme| selected_theme.as_deref().is_none_or(|selected| selected == theme.name)) {
        let accent = THEMES.iter().position(|name| *name == theme.name).unwrap_or(THEMES.len());
        let section = vertical(4);
        section.add_css_class("theme-section");
        section.add_css_class(&format!("accent-{accent}"));
        let all: Vec<usize> = theme.bands.iter().flat_map(|band| band.items.iter().copied()).filter(|&index| allowed(&data.arsenal.items[index], selected_tool.as_deref())).collect();
        let mut packages = BTreeMap::<String, Vec<usize>>::new();
        for &index in &all { if let Some(name) = &data.arsenal.items[index].package { packages.entry(name.clone()).or_default().push(index); } }
        if !packages.is_empty() {
            let names = packages.keys().cloned().collect::<Vec<_>>().join(" · ");
            let body = fold(&section, &tr("Packages"), &names, "packages");
            let package_indices = packages.values().flatten().copied().collect::<Vec<_>>();
            draw_cards(&body, data, &package_indices, accent, tools_present);
        }
        for band in &theme.bands {
            let indices: Vec<_> = band.items.iter().copied().filter(|&index| data.arsenal.items[index].package.is_none() && allowed(&data.arsenal.items[index], selected_tool.as_deref())).collect();
            if indices.is_empty() { continue; }
            let title = band.task.as_deref().map(str::to_owned).unwrap_or_else(|| tr("Unsorted"));
            let names = indices.iter().map(|&index| data.arsenal.items[index].name.as_str()).collect::<Vec<_>>().join(" · ");
            let body = fold(&section, &title, &names, "task-band");
            draw_cards(&body, data, &indices, accent, tools_present);
        }
        if section.first_child().is_some() { content.append(&section); }
    }
}

fn show_body(parent: &gtk::Box, location: &gtk::Box, body: Option<GuideBody>) {
    clear(parent);
    let Some(body) = body else {
        parent.append(&label(&tr("The file could not be read."), "notice"));
        return;
    };
    parent.append(&label(&tr("Instructions"), "title"));
    let copy = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .build();
    copy.buffer().set_text(&body.text);
    copy.add_css_class("source");
    let language = label(&tr("Original text: what the tool reads."), "hint");
    if let Some(spanish) = body.text_es {
        let toggle = gtk::ToggleButton::with_label(&tr("See translation"));
        let (copy, language) = (copy.downgrade(), language.downgrade());
        let original = body.text;
        toggle.connect_toggled(move |toggle| {
            if let (Some(copy), Some(language)) = (copy.upgrade(), language.upgrade()) {
                let translated = toggle.is_active();
                copy.buffer()
                    .set_text(if translated { &spanish } else { &original });
                toggle.set_label(&if translated {
                    tr("See original")
                } else {
                    tr("See translation")
                });
                language.set_label(&if translated {
                    tr("Translated text; the tool reads the original.")
                } else {
                    tr("Original text: what the tool reads.")
                });
            }
        });
        parent.append(&toggle);
    }
    parent.append(&language);
    let scroll = scroll(&copy);
    scroll.set_min_content_height(260);
    parent.append(&scroll);
    if body.cut {
        parent.append(&label(&tr("Only the first 256 KB are shown."), "hint"));
    }
    if !body.files.is_empty() {
        let files = gtk::Expander::new(Some(&trf(
            "Files ({n})",
            &[("n", &(body.files.len() + body.more_files).to_string())],
        )));
        let items = vertical(4);
        for file in body.files {
            items.append(&label(&file, "source"));
        }
        if body.more_files > 0 {
            items.append(&label(
                &trf("and {n} more", &[("n", &body.more_files.to_string())]),
                "hint",
            ));
        }
        if body.files_cut {
            items.append(&label(
                &tr("The folder holds more files than are counted here."),
                "hint",
            ));
        }
        files.set_child(Some(&items));
        location.append(&files);
    }
}

fn ago(at: i64, now: i64) -> String {
    let seconds = now.saturating_sub(at);
    match seconds {
        ..=59 => tr("just now"),
        60..=3599 => trf(
            "{minutes} min ago",
            &[("minutes", &(seconds / 60).to_string())],
        ),
        3600..=86399 => trf("{hours} h ago", &[("hours", &(seconds / 3600).to_string())]),
        _ => trf("{days} d ago", &[("days", &(seconds / 86400).to_string())]),
    }
}

fn count(count: usize, words: [&str; 2]) -> String {
    trf(
        words[usize::from(count != 1)],
        &[("count", &count.to_string())],
    )
}

fn synchronization(sync: &Status) -> Option<gtk::Box> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let changes = |n| count(n, [t!("{count} change"), t!("{count} changes")]);
    let items = |n| count(n, [t!("{count} item"), t!("{count} items")]);
    let (title, text) = match model::sync_mark(sync, now) {
        SyncMark::Error => (
            t!("Sync error"),
            trf(
                "The last run failed: {error}.",
                &[("error", sync.error.as_deref().unwrap_or_default())],
            ),
        ),
        SyncMark::Receiving => (
            t!("Receiving"),
            trf(
                "{changes} waiting for files still on their way.",
                &[("changes", &changes(sync.pending.len()))],
            ),
        ),
        SyncMark::Attention {
            conflicts,
            refused,
            removed,
        } => {
            let mut parts = Vec::new();
            if conflicts > 0 {
                parts.push(trf(
                    "{conflicts} kept both versions",
                    &[(
                        "conflicts",
                        &count(conflicts, [t!("{count} conflict"), t!("{count} conflicts")]),
                    )],
                ));
            }
            if refused > 0 {
                parts.push(trf("{items} refused", &[("items", &items(refused))]));
            }
            if removed > 0 {
                parts.push(trf(
                    "{items} deleted on another computer, a copy kept here",
                    &[("items", &items(removed))],
                ));
            }
            (
                t!("Needs a look"),
                trf("{parts}. See the details.", &[("parts", &parts.join("; "))]),
            )
        }
        SyncMark::Published => {
            let behind: Vec<_> = sync
                .peers
                .iter()
                .filter(|p| p.applied_mine < p.published_mine)
                .collect();
            let hosts = behind
                .iter()
                .map(|p| p.host.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let count = behind
                .iter()
                .map(|p| p.published_mine - p.applied_mine)
                .max()
                .unwrap_or_default();
            let mut values = vec![("hosts", hosts), ("changes", changes(count as usize))];
            let phrase = match behind.first().and_then(|peer| peer.last_heard) {
                Some(at) => {
                    values.push(("time", ago(at, now)));
                    t!("{hosts} has not applied {changes} from here yet (last heard {time}).")
                }
                None => t!("{hosts} has not applied {changes} from here yet."),
            };
            let values: Vec<_> = values
                .iter()
                .map(|(key, value)| (*key, value.as_str()))
                .collect();
            (t!("Published"), trf(phrase, &values))
        }
        SyncMark::Quiet => return None,
    };
    let status = vertical(6);
    status.add_css_class("sync");
    status.append(&label(&format!("{} · {text}", tr(title)), "notice"));
    let details = gtk::Expander::new(Some(&tr("Synchronization details")));
    let facts = vertical(6);
    for (name, value) in [
        (
            tr("This computer"),
            trf(
                "{host} · {count} change(s) published",
                &[("host", &sync.host), ("count", &sync.published.to_string())],
            ),
        ),
        (
            tr("Shared folder"),
            format!("{} {}", sync.folder, tr("(Syncthing carries it)")),
        ),
        (
            tr("Last check"),
            sync.last_success
                .map(|at| ago(at, now))
                .unwrap_or_else(|| tr("not yet")),
        ),
    ] {
        facts.append(&label(&format!("{name} · {value}"), "hint"));
    }
    for peer in &sync.peers {
        let value = trf(
            "applied {applied} of {published} change(s) from here",
            &[
                ("applied", &peer.applied_mine.to_string()),
                ("published", &peer.published_mine.to_string()),
            ],
        );
        let heard = peer
            .last_heard
            .map(|at| {
                format!(
                    " · {}",
                    trf("last heard {time}", &[("time", &ago(at, now))])
                )
            })
            .unwrap_or_default();
        facts.append(&label(&format!("{} · {value}{heard}", peer.host), "hint"));
    }
    for (title, notes) in model::notes(sync)
        .into_iter()
        .filter(|(_, notes)| !notes.is_empty())
    {
        facts.append(&label(&tr(title), "title"));
        for note in notes {
            facts.append(&label(
                &format!(
                    "{} ({}, {}) — {}",
                    note.name,
                    note.kind,
                    ago(note.at, now),
                    note.detail
                ),
                "hint",
            ));
        }
    }
    details.set_child(Some(&facts));
    status.append(&details);
    Some(status)
}

/// "Received from another computer": each change another computer sent, what it does, its
/// files with scripts marked, and Accept / Refuse. Nothing of it is usable until accepted.
fn received(
    root: &gtk::Box,
    incoming: &[Incoming],
    this_device: &str,
) -> Option<gtk::Box> {
    if incoming.is_empty() {
        return None;
    }
    let section = vertical(6);
    section.add_css_class("sync");
    section.append(&label(&tr("Received from another computer"), "title"));
    section.append(&label(
        &tr("Nothing here is used or applied to Claude Code or Codex until you accept it."),
        "hint",
    ));
    let cards = vertical(8);
    for change in incoming {
        let card = vertical(4);
        card.append(&label(
            &trf(
                "{name} · from {host} · {change}",
                &[
                    ("name", &change.name),
                    ("host", &change.host),
                    ("change", &tr(model::incoming_change(change))),
                ],
            ),
            "notice",
        ));
        if !this_device.is_empty() && change.device == this_device {
            card.append(&label(
                &tr("Says it comes from this computer, but this computer did not publish it."),
                "notice",
            ));
        }
        if change.scripts {
            card.append(&label(&tr("Brings scripts."), "notice"));
        }
        if change.kind == "capability" && change.records.len() > 1 {
            card.append(&label(
                &trf(
                    "Also brings {count} older revision(s).",
                    &[("count", &(change.records.len() - 1).to_string())],
                ),
                "hint",
            ));
        }
        if !change.files.is_empty() {
            let files = vertical(2);
            for file in &change.files {
                let (script, line) = model::incoming_file(file);
                let text = if script {
                    trf("{file} (script)", &[("file", &line)])
                } else {
                    line
                };
                files.append(&label(&text, "hint"));
            }
            let expander = gtk::Expander::new(Some(&trf(
                "{count} file(s)",
                &[("count", &change.files.len().to_string())],
            )));
            expander.set_child(Some(&files));
            card.append(&expander);
        }
        let actions = horizontal(8);
        for (key, accept) in [(t!("Accept"), true), (t!("Refuse"), false)] {
            let action = button(key, "compact-action");
            action.update_property(&[gtk::accessible::Property::Label(&trf(
                if accept {
                    t!("Accept {name} from {host}")
                } else {
                    t!("Refuse {name} from {host}")
                },
                &[("name", &change.name), ("host", &change.host)],
            ))]);
            let root = root.downgrade();
            let (offer, section) = (change.clone(), section.downgrade());
            action.connect_clicked(move |_| {
                if let Some(section) = section.upgrade() {
                    section.set_sensitive(false);
                }
                let (root, offer) = (root.clone(), offer.clone());
                glib::spawn_future_local(async move {
                    let result = gio::spawn_blocking(move || {
                        let decided = library::decide(&offer, accept);
                        (Data::load(), decided)
                    })
                    .await;
                    let (Some(root), Ok((data, decided))) = (root.upgrade(), result) else {
                        return;
                    };
                    let screen = render(&root, data);
                    let problem = match decided {
                        Decided::Done => None,
                        Decided::Kept => Some(t!(
                            "The decision is kept; applying it failed and is retried on the next sync."
                        )),
                        Decided::Failed => Some(t!(
                            "Nothing was decided: the change was replaced or the library could not be written. Look at it again."
                        )),
                    };
                    if let Some(problem) = problem {
                        screen.prepend(&label(&tr(problem), "notice"));
                    }
                });
            });
            actions.append(&action);
        }
        card.append(&actions);
        cards.append(&card);
    }
    // Many changes arrive at once the first time two computers meet: they scroll, the rest of
    // the Arsenal stays in view.
    let list = gtk::ScrolledWindow::builder()
        .child(&cards)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(320)
        .build();
    section.append(&list);
    Some(section)
}

fn read_sync() -> Status {
    let Some(paths) = sync::Paths::from_env() else {
        return Status::default();
    };
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    sync::read_status(&paths, host.trim())
}

fn watch_sync(root: &gtk::Box, stripe: &gtk::Box, mut previous: Status) {
    let (root, stripe) = (root.downgrade(), stripe.downgrade());
    glib::spawn_future_local(async move {
        loop {
            glib::timeout_future_seconds(4).await;
            if stripe.upgrade().is_none() {
                break;
            }
            let Some(visible) = root.upgrade().map(|root| root.is_mapped()) else {
                break;
            };
            if !visible {
                continue;
            }
            let Ok(status) = gio::spawn_blocking(read_sync).await else {
                continue;
            };
            if status == previous {
                continue;
            }
            let Some(stripe) = stripe.upgrade() else {
                break;
            };
            let expanded = stripe
                .first_child()
                .and_then(|stripe| stripe.last_child())
                .and_downcast::<gtk::Expander>()
                .is_some_and(|detail| detail.is_expanded());
            fill_sync(&stripe, &status, expanded);
            previous = status;
        }
    });
}

/// The library line: what is imported, what is new on disk, and the two actions on it.
fn library_bar(root: &gtk::Box, library: Option<&Library>) -> gtk::Box {
    let bar = horizontal(6);
    bar.add_css_class("library-bar");
    let status = match library {
        Some(lib) => trf(
            "Library: {imported} imported · {new} new on disk",
            &[
                ("imported", &lib.imported.to_string()),
                ("new", &lib.eligible.len().to_string()),
            ],
        ),
        None => tr("New capabilities could not be read."),
    };
    let caption = label(&status, "hint");
    caption.set_hexpand(true);
    bar.append(&caption);
    let scan = button(t!("Scan again"), "action");
    let (weak, line) = (root.downgrade(), bar.downgrade());
    scan.connect_clicked(move |_| {
        reload(
            &weak,
            &line,
            || Ok(()),
            t!("New capabilities could not be read."),
        )
    });
    bar.append(&scan);
    if let Some(lib) = library.filter(|lib| !lib.eligible.is_empty()) {
        let control = gtk::Button::with_label(&trf(
            "Import the {count} new capabilities",
            &[("count", &lib.eligible.len().to_string())],
        ));
        let (weak, line) = (root.downgrade(), bar.downgrade());
        let ids = lib.eligible.clone();
        control.connect_clicked(move |_| {
            let ids = ids.clone();
            reload(
                &weak,
                &line,
                move || library::import(&ids),
                t!("It could not be saved."),
            )
        });
        bar.append(&control);
    }
    bar
}

/// Runs one library action off the main thread and draws the Arsenal again with what it left.
/// The line stays insensitive meanwhile, so the action cannot be started twice.
fn reload(
    root: &glib::WeakRef<gtk::Box>,
    line: &glib::WeakRef<gtk::Box>,
    work: impl FnOnce() -> Result<(), arsenal::store::Error> + Send + 'static,
    failure: &'static str,
) {
    if let Some(line) = line.upgrade() {
        line.set_sensitive(false);
    }
    let (root, line) = (root.clone(), line.clone());
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || {
            let failed = work().is_err();
            (Data::load(), failed)
        })
        .await;
        let Some(root) = root.upgrade() else { return };
        match result {
            Ok((data, failed)) => {
                let screen = render(&root, data);
                if failed {
                    screen.prepend(&label(&tr(failure), "notice"));
                }
            }
            Err(_) => {
                if let Some(line) = line.upgrade() {
                    line.set_sensitive(true);
                }
                root.prepend(&label(&tr(failure), "notice"));
            }
        }
    });
}

fn find_claude() -> Option<PathBuf> {
    std::env::var_os("PATH")?.to_string_lossy().split(':')
        .map(PathBuf::from).map(|dir| dir.join("claude"))
        .find(|path| path.is_file())
}

fn start_order(root: &gtk::Box, data: &Rc<Data>, status: &gtk::Box, button: &gtk::Button) {
    let Some(directory) = data.order_directory.clone() else {
        status.append(&label(&tr("Could not save the order."), "notice"));
        return;
    };
    let Some(executable) = find_claude() else {
        status.append(&label(&tr("Claude Code could not be started."), "notice"));
        return;
    };
    button.set_sensitive(false);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_handle = cancel.clone();
    let cancel_button = gtk::Button::with_label(&tr("Cancel"));
    cancel_button.connect_clicked(move |_| cancel_handle.store(true, std::sync::atomic::Ordering::Release));
    status.append(&label(&tr("Ordering your arsenal…"), "hint"));
    status.append(&cancel_button);
    let arsenal = data.arsenal.clone();
    let language = if i18n::lang() == Lang::Es { "es" } else { "en" };
    let root = root.downgrade();
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || order::run(&directory, &arsenal, language, &cancel, &ClaudeRunner { executable })).await;
        let Some(root) = root.upgrade() else { return };
        let (data, failure) = match result {
            Ok(Ok(_)) => (Data::load(), None),
            Ok(Err(error)) => (Data::load(), Some(error)),
            Err(_) => (Data::load(), Some(OrderFailure::Process)),
        };
        let screen = render(&root, data);
        if let Some(error) = failure {
            let message = match error {
                OrderFailure::Cancelled => t!("Ordering was cancelled."),
                OrderFailure::Timeout => t!("Ordering took too long."),
                OrderFailure::Process => t!("Claude Code could not be started."),
                OrderFailure::Output => t!("Claude Code returned no valid order."),
                OrderFailure::Storage => t!("Could not save the order."),
            };
            screen.prepend(&label(&tr(message), "notice"));
        }
    });
}

fn refresh(content: &glib::WeakRef<gtk::Box>, data: &Rc<Data>, selection: &Selection) {
    if let Some(content) = content.upgrade() {
        fill(&content, data, selection);
    }
}

fn theme_header(data: &Rc<Data>, content: &gtk::Box, selection: &Selection) -> gtk::Box {
    let heading = horizontal(20);
    heading.add_css_class("arsenal-header");
    let title = label(&tr("Arsenal"), "arsenal-title");
    title.set_wrap(false);
    heading.append(&title);
    if data.has_order {
        let area = horizontal(8);
        area.add_css_class("theme-tabs");
        area.set_hexpand(true);
        fill_tabs(&area, data, content, selection);
        heading.append(&area);
    }
    heading
}

fn theme_count(theme: &data::Theme) -> usize {
    theme.bands.iter().map(|band| band.items.len()).sum()
}

/// Pestañas de temas: las elegidas en su orden; las demás y las que no entran, en «More».
fn fill_tabs(area: &gtk::Box, data: &Rc<Data>, content: &gtk::Box, selection: &Selection) {
    clear(area);
    let names: Vec<String> = data.arsenal.themes.iter().map(|theme| theme.name.clone()).collect();
    let saved = data.order_directory.as_deref().and_then(pinned::read);
    let arranged = pinned::arrange(&names, saved.as_deref());
    let bar = horizontal(2);
    let more = gtk::MenuButton::new();
    more.set_label(&tr("More"));
    more.add_css_class("theme-tab");
    let options = vertical(2);
    let popover = gtk::Popover::new();
    let mut group: Option<gtk::ToggleButton> = None;
    let mut tabs: Vec<(String, bool, gtk::ToggleButton, gtk::Button)> = Vec::new();
    for (name, shown) in &arranged {
        let count = data.arsenal.themes.iter().find(|theme| &theme.name == name).map_or(0, theme_count);
        let tab = gtk::ToggleButton::new();
        let tab_content = horizontal(6);
        let tab_name = label(name, "theme-name");
        tab_name.set_wrap(false);
        tab_content.append(&tab_name);
        let tab_count = label(&count.to_string(), "theme-count");
        tab_count.set_wrap(false);
        tab_content.append(&tab_count);
        tab.set_child(Some(&tab_content));
        tab.set_group(group.as_ref());
        group = Some(tab.clone());
        tab.add_css_class("theme-tab");
        tab.set_active(selection.borrow().0.as_deref() == Some(name.as_str()));
        let weak_content = content.downgrade();
        let shared = data.clone();
        let selected = selection.clone();
        let chosen = name.clone();
        tab.connect_toggled(move |tab| {
            if tab.is_active() {
                selected.borrow_mut().0 = Some(chosen.clone());
                refresh(&weak_content, &shared, &selected);
            }
        });
        bar.append(&tab);
        let option = gtk::Button::with_label(name);
        option.add_css_class("flat");
        let target = tab.downgrade();
        let menu = popover.downgrade();
        option.connect_clicked(move |_| {
            if let Some(menu) = menu.upgrade() { menu.popdown(); }
            if let Some(tab) = target.upgrade() { tab.set_active(true); }
        });
        options.append(&option);
        tabs.push((name.clone(), *shown, tab, option));
    }
    popover.set_child(Some(&options));
    more.set_popover(Some(&popover));
    bar.append(&more);
    // External: la fila no fija el ancho mínimo de la ventana.
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .hexpand(true)
        .child(&bar)
        .build();
    area.append(&scroller);
    area.append(&choose_themes(area, data, content, selection, &arranged));
    let natural = |widget: &gtk::Widget| widget.measure(gtk::Orientation::Horizontal, -1).1;
    // Anchos medidos en el primer cuadro (ya con estilo), con todo visible: un widget oculto mide 0.
    let measured: RefCell<Option<(Vec<i32>, i32)>> = RefCell::new(None);
    let selection = selection.clone();
    let last: RefCell<Option<(i32, Option<String>)>> = RefCell::new(None);
    scroller.add_tick_callback(move |scroller, _| {
        let key = (scroller.width(), selection.borrow().0.clone());
        if last.borrow().as_ref() == Some(&key) { return glib::ControlFlow::Continue; }
        let mut measured = measured.borrow_mut();
        let (widths, more_width) = measured.get_or_insert_with(|| (tabs.iter().map(|(_, _, tab, _)| natural(tab.upcast_ref())).collect(), natural(more.upcast_ref())));
        // Candidatas: las elegidas, y la abierta aunque no esté elegida.
        let candidates: Vec<usize> = (0..tabs.len()).filter(|&index| tabs[index].1 || key.1.as_deref() == Some(tabs[index].0.as_str())).collect();
        let candidate_widths: Vec<i32> = candidates.iter().map(|&index| widths[index]).collect();
        let open = candidates.iter().position(|&index| key.1.as_deref() == Some(tabs[index].0.as_str()));
        let fits = fit_chips(&candidate_widths, *more_width, 2, key.0, open);
        let mut show = vec![false; tabs.len()];
        for (slot, &index) in candidates.iter().enumerate() { show[index] = fits[slot]; }
        for ((_, _, tab, option), shown) in tabs.iter().zip(&show) {
            tab.set_visible(*shown);
            option.set_visible(!*shown);
        }
        more.set_visible(show.iter().any(|shown| !shown));
        *last.borrow_mut() = Some(key);
        glib::ControlFlow::Continue
    });
}

/// «Choose themes»: tildar las que van en la fila y arrastrarlas (o Alt+↑/↓) para ordenarlas.
/// Se guarda al cerrar la ventanita.
fn choose_themes(area: &gtk::Box, data: &Rc<Data>, content: &gtk::Box, selection: &Selection, arranged: &[(String, bool)]) -> gtk::MenuButton {
    let button = gtk::MenuButton::new();
    // Con hijo propio (no set_label) el MenuButton no dibuja la flecha.
    button.set_child(Some(&gtk::Label::new(Some(&tr("Choose themes")))));
    button.add_css_class("choose-themes");
    button.set_valign(gtk::Align::Center);
    let state: Rc<RefCell<Vec<(String, bool)>>> = Rc::new(RefCell::new(arranged.to_vec()));
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    list.add_css_class("theme-choices");
    let box_ = vertical(4);
    box_.append(&label(&tr("Themes shown at the top · drag to reorder"), "hint"));
    box_.append(&list);
    let popover = gtk::Popover::new();
    popover.set_child(Some(&box_));
    button.set_popover(Some(&popover));
    fill_choices(&list, &state);
    let area = area.downgrade();
    let content = content.downgrade();
    let data = data.clone();
    let selection = selection.clone();
    let before = arranged.to_vec();
    popover.connect_closed(move |_| {
        let now = state.borrow().clone();
        if now == before { return; }
        let chosen: Vec<String> = now.iter().filter(|(_, shown)| *shown).map(|(name, _)| name.clone()).collect();
        if let Some(directory) = data.order_directory.as_deref()
            && let Err(error) = pinned::write(directory, &chosen)
        {
            eprintln!("arsenal: no se guardaron los temas: {error}");
        }
        // Rehacer las pestañas después de que termine de cerrarse la ventanita.
        let (area, content, data, selection) = (area.clone(), content.clone(), data.clone(), selection.clone());
        glib::idle_add_local_once(move || {
            if let (Some(area), Some(content)) = (area.upgrade(), content.upgrade()) {
                fill_tabs(&area, &data, &content, &selection);
            }
        });
    });
    button
}

fn fill_choices(list: &gtk::ListBox, state: &Rc<RefCell<Vec<(String, bool)>>>) {
    while let Some(row) = list.first_child() { list.remove(&row); }
    let rows = state.borrow().clone();
    for (index, (name, shown)) in rows.iter().enumerate() {
        let line = horizontal(10);
        let check = gtk::CheckButton::with_label(name);
        check.set_active(*shown);
        check.set_hexpand(true);
        let toggled = state.clone();
        check.connect_toggled(move |check| {
            if let Some(entry) = toggled.borrow_mut().get_mut(index) { entry.1 = check.is_active(); }
        });
        line.append(&check);
        let grip = label("⋮⋮", "grip");
        grip.set_wrap(false);
        line.append(&grip);
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&line));
        row.update_property(&[gtk::accessible::Property::Description(&tr("Alt+Up or Alt+Down to move"))]);
        let source = gtk::DragSource::new();
        source.set_actions(gtk::gdk::DragAction::MOVE);
        source.connect_prepare(move |_, _, _| Some(gtk::gdk::ContentProvider::for_value(&(index as u32).to_value())));
        row.add_controller(source);
        let target = gtk::DropTarget::new(u32::static_type(), gtk::gdk::DragAction::MOVE);
        let (dropped_state, dropped_list) = (state.clone(), list.downgrade());
        target.connect_drop(move |_, value, _, _| {
            let Ok(from) = value.get::<u32>() else { return false };
            move_choice(&dropped_state, from as usize, index);
            if let Some(list) = dropped_list.upgrade() { fill_choices(&list, &dropped_state); }
            true
        });
        row.add_controller(target);
        let keys = gtk::EventControllerKey::new();
        let (key_state, key_list) = (state.clone(), list.downgrade());
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            if !modifiers.contains(gtk::gdk::ModifierType::ALT_MASK) { return glib::Propagation::Proceed; }
            let to = match key {
                gtk::gdk::Key::Up if index > 0 => index - 1,
                gtk::gdk::Key::Down => index + 1,
                _ => return glib::Propagation::Proceed,
            };
            if to >= key_state.borrow().len() { return glib::Propagation::Stop; }
            move_choice(&key_state, index, to);
            if let Some(list) = key_list.upgrade() {
                fill_choices(&list, &key_state);
                if let Some(row) = list.row_at_index(to as i32) { row.grab_focus(); }
            }
            glib::Propagation::Stop
        });
        row.add_controller(keys);
        list.append(&row);
    }
}

fn move_choice(state: &Rc<RefCell<Vec<(String, bool)>>>, from: usize, to: usize) {
    let mut rows = state.borrow_mut();
    if from >= rows.len() || to >= rows.len() || from == to { return; }
    let entry = rows.remove(from);
    rows.insert(to, entry);
}

/// Qué pestañas entran en `width`: la abierta siempre, después las primeras en orden; si falta lugar se reserva «More».
fn fit_chips(widths: &[i32], more: i32, gap: i32, width: i32, selected: Option<usize>) -> Vec<bool> {
    let total: i32 = widths.iter().map(|w| w + gap).sum::<i32>() - gap;
    if total <= width { return vec![true; widths.len()]; }
    let mut budget = width - more;
    let mut show = vec![false; widths.len()];
    if let Some(index) = selected {
        show[index] = true;
        budget -= widths[index] + gap;
    }
    for (index, w) in widths.iter().enumerate() {
        if show[index] { continue; }
        if w + gap > budget { break; }
        show[index] = true;
        budget -= w + gap;
    }
    show
}

fn tool_selector(data: &Rc<Data>, content: &gtk::Box, selection: &Selection) -> Option<gtk::Box> {
    let tools: BTreeSet<String> = data.arsenal.items.iter().flat_map(|item| item.tools.iter().cloned()).collect();
    if tools.len() < 2 { return None; }
    let row = horizontal(4);
    row.add_css_class("tool-selector");
    let all = gtk::ToggleButton::with_label(&tr("All"));
    all.set_active(selection.borrow().1.is_none());
    row.append(&all);
    let mut group = Some(all.clone());
    for tool in tools {
        let button = gtk::ToggleButton::with_label(tool_name(&tool));
        button.set_group(group.as_ref());
        group = Some(button.clone());
        button.set_active(selection.borrow().1.as_deref() == Some(tool.as_str()));
        let content = content.downgrade();
        let data = data.clone();
        let selection = selection.clone();
        let selected = tool.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                selection.borrow_mut().1 = Some(selected.clone());
                refresh(&content, &data, &selection);
            }
        });
        row.append(&button);
    }
    let content = content.downgrade();
    let data = data.clone();
    let selection = selection.clone();
    all.connect_toggled(move |button| if button.is_active() {
        selection.borrow_mut().1 = None;
        refresh(&content, &data, &selection);
    });
    Some(row)
}

fn render(root: &gtk::Box, data: Data) -> gtk::Box {
    let drawn = Instant::now();
    clear(root);
    SHOWN.with(|shown| *shown.borrow_mut() = Some(data.shown()));
    let data = Rc::new(data);
    let first_theme = data.has_order.then(|| data.arsenal.themes.first().map(|theme| theme.name.clone())).flatten();
    let selection = Rc::new(RefCell::new((first_theme, None)));
    let content = vertical(4);
    content.add_css_class("content");
    let header = theme_header(&data, &content, &selection);
    root.append(&header);
    let actions = horizontal(8);
    actions.add_css_class("arsenal-controls");
    let order_button = button(if data.has_order { t!("Order again") } else { t!("Order my arsenal") }, "action");
    let status = horizontal(8);
    let root_weak = root.downgrade();
    let data_for_order = data.clone();
    let status_weak = status.downgrade();
    let order_button_weak = order_button.downgrade();
    order_button.connect_clicked(move |_| {
        if let (Some(root), Some(status), Some(button)) = (root_weak.upgrade(), status_weak.upgrade(), order_button_weak.upgrade()) {
            start_order(&root, &data_for_order, &status, &button);
        }
    });
    if let Some(selector) = tool_selector(&data, &content, &selection) {
        selector.set_hexpand(true);
        actions.append(&selector);
    } else {
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        actions.append(&spacer);
    }
    order_button.set_halign(gtk::Align::End);
    actions.append(&order_button);
    if !data.has_order { actions.append(&label(&tr("Uses your agent."), "hint")); }
    root.append(&actions);
    if let Some(section) = received(root, &data.incoming, &data.device) {
        root.append(&section);
    }
    root.append(&status);
    fill(&content, &data, &selection);
    root.append(&scroll(&content));
    root.append(&library_bar(root, data.library.as_ref()));
    timing("ars:draw", drawn);
    content
}

pub fn build() -> gtk::Box {
    let root = vertical(0);
    root.add_css_class("arsenal");
    root.append(&label(&tr("Reading…"), "hint"));
    let weak = root.downgrade();
    glib::spawn_future_local(async move {
        match gio::spawn_blocking(Data::load).await {
            Ok(data) => {
                if let Some(root) = weak.upgrade() {
                    render(&root, data);
                }
            }
            Err(_) => {
                if let Some(root) = weak.upgrade() {
                    clear(&root);
                    root.append(&label(
                        &tr("The skills on disk could not be read."),
                        "notice",
                    ));
                }
            }
        }
    });
    root
}

/// Vuelve a leer el disco por detrás y dibuja de nuevo solo si algo cambió.
pub fn refresh_page(root: &gtk::Box) {
    let weak = root.downgrade();
    glib::spawn_future_local(async move {
        let Ok(data) = gio::spawn_blocking(Data::load).await else { return };
        let Some(root) = weak.upgrade() else { return };
        if SHOWN.with(|shown| shown.borrow().as_ref() != Some(&data.shown())) {
            render(&root, data);
        }
    });
}

fn fill_sync(stripe: &gtk::Box, status: &Status, expanded: bool) {
    clear(stripe);
    let Some(shown) = synchronization(status) else {
        stripe.append(&label(&tr("Nothing to report."), "hint"));
        return;
    };
    if let Some(detail) = shown.last_child().and_downcast::<gtk::Expander>() {
        detail.set_expanded(expanded);
    }
    stripe.append(&shown);
}

/// La página de Ajustes con el estado de la sincronización entre computadoras.
pub fn build_sync() -> gtk::Box {
    let root = vertical(10);
    root.add_css_class("arsenal");
    root.add_css_class("sync-page");
    root.set_vexpand(true);
    root.append(&label(&tr("Synchronization"), "settings-title"));
    let stripe = vertical(0);
    stripe.append(&label(&tr("Reading…"), "hint"));
    root.append(&stripe);
    let (weak_root, weak_stripe) = (root.downgrade(), stripe.downgrade());
    glib::spawn_future_local(async move {
        let Ok(status) = gio::spawn_blocking(read_sync).await else { return };
        let (Some(root), Some(stripe)) = (weak_root.upgrade(), weak_stripe.upgrade()) else { return };
        fill_sync(&stripe, &status, false);
        watch_sync(&root, &stripe, status);
    });
    root
}

#[cfg(test)]
mod tests {
    use super::fit_chips;

    #[test]
    fn chips_fall_into_more_and_keep_the_selected_one() {
        let widths = [50, 80, 90, 70];
        // 50+80+90+70 + 3 espacios de 6 = 308.
        assert_eq!(fit_chips(&widths, 60, 6, 308, None), vec![true; 4]);
        // 202 - 60 de «More» = 142: entran 50+6 y 80+6.
        assert_eq!(fit_chips(&widths, 60, 6, 202, None), vec![true, true, false, false]);
        // El elegido (índice 3) va siempre, aunque quede fuera por orden.
        assert_eq!(fit_chips(&widths, 60, 6, 202, Some(3)), vec![true, false, false, true]);
        // Sin lugar para nada: solo el elegido.
        assert_eq!(fit_chips(&widths, 60, 6, 50, Some(1)), vec![false, true, false, false]);
    }
}
