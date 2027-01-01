use std::{
    cell::RefCell,
    rc::Rc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use gtk::{gio, glib, prelude::*};
use wyss_console::{
    agentconfig::{Bounds, Environment, inventory},
    agentconfig::guide::{self, Guide, GuideEntry},
    arsenal::{
        self,
        data::{self, Arsenal, Item, OrderFile},
        sheet::{self, Sheet},
        cases::{self, Case, Chosen},
        order::{self, ClaudeRunner, Failure as OrderFailure},
        store::Incoming,
        tree,
        sync::{self, Status},
    },
};
use std::{collections::{BTreeMap, BTreeSet}, path::PathBuf, sync::{Arc, atomic::AtomicBool}};

use super::{
    enroll,
    library::{self, Decided, Library},
    model::{self, SyncMark, TOOLS},
};
use crate::{
    i18n::{self, Lang, tr, trf},
    personalization::{button, clear, header, horizontal, label, scroll, sidebar, single_line, timing, vertical},
    t,
};

/// What was used and when, and taking out what is not.
#[path = "usage.rs"]
mod usage;

/// Lo que la pestaña muestra: si vuelve igual, no se dibuja de nuevo.
#[derive(PartialEq)]
struct Shown {
    arsenal: Arsenal,
    library: Option<(usize, BTreeSet<String>)>,
    incoming: Vec<Incoming>,
    has_order: bool,
    spanish: bool,
    sheets: BTreeMap<String, Sheet>,
    cases: Vec<Case>,
    chosen: BTreeMap<String, Chosen>,
    used: BTreeMap<String, u64>,
}

thread_local! {
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
}

struct Data {
    device: String,
    sync_generation: u64,
    incoming: Vec<Incoming>,
    library: Option<Library>,
    arsenal: Arsenal,
    guide: Option<(Guide, guide::Places)>,
    order_directory: Option<PathBuf>,
    has_order: bool,
    sheets: BTreeMap<String, Sheet>,
    cases: Vec<Case>,
    chosen: RefCell<BTreeMap<String, Chosen>>,
    /// The last day each skill was used, by the name Claude Code gives it.
    used: BTreeMap<String, u64>,
    /// The same for Codex, by the name of its folder. Its sessions are long, so only the page that
    /// tells it reads them, and nothing waits for it.
    used_codex: RefCell<Option<BTreeMap<String, u64>>>,
}

impl Data {
    fn load() -> Self {
        let started = Instant::now();
        let sync = read_sync();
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
        let sheets = order_directory.as_deref().map(|dir| sheet::read(dir, i18n::lang() == Lang::En)).unwrap_or_default();
        let use_cases = order_directory.as_deref().map(cases::read).unwrap_or_default();
        let chosen = RefCell::new(order_directory.as_deref().map(cases::chosen).unwrap_or_default());
        let used = wyss_console::native::state_paths().map(|(base, home)| arsenal::used::read(&home, &base, offset())).unwrap_or_default();
        let data = Self {
            used,
            used_codex: RefCell::default(),
            sheets,
            cases: use_cases,
            chosen,
            device: sync.device,
            sync_generation: sync.generation,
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
            sheets: self.sheets.clone(),
            cases: self.cases.clone(),
            chosen: self.chosen.borrow().clone(),
            used: self.used.clone(),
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
    let Some((guide, _)) = &data.guide else { return };
    let mut shown = BTreeSet::new();
    for &index in entries {
        let text = description(&guide.entries[index]);
        let text = plain(text);
        if shown.insert(text.clone()) { body.append(&label(&text, "detail-text")); }
    }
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
}

fn item_kind_label(kind: &str) -> &'static str {
    match kind { "mcp" => t!("MCP"), "agent" => t!("Agent"), "hook" => t!("Hook"), _ => t!("Skill") }
}

fn allowed(item: &Item, tool: Option<&str>) -> bool { tool.is_none_or(|tool| item.tools.contains(tool)) }

/// What an entry does, without the part that tells the agent when to load it ("Use when…").
/// That part is for the agent and still shows in the instructions below.
fn plain(text: &str) -> String {
    const CUES: [&str; 10] = ["Use when", "Use this skill", "Use it when", "Use for", "Trigger", "Triggers on", "Úsalo cuando", "Usalo cuando", "Usar cuando", "Úsala cuando"];
    let cut = CUES.iter().filter_map(|cue| text.find(cue)).filter(|&at| at > 0).min().unwrap_or(text.len());
    let kept = text[..cut].trim().trim_end_matches([',', ';', '—', '-', ':']).trim();
    if kept.is_empty() { text.trim().to_owned() } else { kept.to_owned() }
}

fn short_description(item: &Item) -> String {
    item.summary.clone().filter(|text| !text.is_empty()).unwrap_or_else(|| {
        if item.description == "MCP server" { tr("MCP server") } else { plain(&item.description) }
    })
}

/// One line of the list: an entry, or a whole package as one.
struct Row {
    key: String,
    name: String,
    line: String,
    package: bool,
    members: Vec<usize>,
}

/// Groups in tree order with their rows. A package goes once, where most of its entries are.
fn rows(data: &Data, tool: Option<&str>) -> Vec<(String, Vec<Row>)> {
    let items = &data.arsenal.items;
    let mut votes: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    let mut members: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for theme in &data.arsenal.themes {
        for &index in theme.bands.iter().flat_map(|band| band.items.iter()) {
            if let Some(package) = &items[index].package {
                *votes.entry(package).or_default().entry(&theme.name).or_default() += 1;
                if allowed(&items[index], tool) { members.entry(package).or_default().push(index); }
            }
        }
    }
    let home = |package: &str| votes.get(package).and_then(|count| count.iter().max_by_key(|(_, n)| **n)).map(|(theme, _)| *theme);
    let mut groups: Vec<(String, Vec<Row>)> = Vec::new();
    let mut place = |theme: &str, mut row: Row| {
        // The page shows skills only: hooks, servers and agents stay out.
        if !matches!(row.key.split_once('/'), Some(("skill" | "package", _))) { return; }
        if let Some(sheet) = sheet_of(data, &row) { row.line = sheet.title.clone(); }
        match groups.iter_mut().find(|(name, _)| name == theme) {
            Some((_, list)) => list.push(row),
            None => groups.push((theme.to_owned(), vec![row])),
        }
    };
    for theme in &data.arsenal.themes {
        for index in theme.bands.iter().flat_map(|band| band.items.iter().copied()).filter(|&index| items[index].package.is_none() && allowed(&items[index], tool)) {
            place(&theme.name, Row { key: items[index].key.clone(), name: items[index].name.clone(), line: short_description(&items[index]), package: false, members: vec![index] });
        }
        for (package, inside) in &members {
            if home(package) != Some(theme.name.as_str()) { continue; }
            let count = if inside.len() == 1 && !items[inside[0]].uses.is_empty() { items[inside[0]].uses.len() } else { inside.len() };
            place(&theme.name, Row { key: format!("package/{package}"), name: (*package).to_owned(), line: trf("Package · {count} inside", &[("count", &count.to_string())]), package: true, members: inside.clone() });
        }
    }
    for (_, list) in &mut groups { list.sort_by_key(|row| row.name.to_lowercase()); }
    groups.sort_by_key(|(id, _)| tree::rank(id).unwrap_or(usize::MAX));
    groups
}

/// When a row was last used, in words; for a package, the latest of what is inside. `None` when
/// no agent that keeps the record has it.
fn last_used(data: &Data, row: &Row, today: u64) -> Option<String> {
    let names: Vec<&String> = row.members.iter().flat_map(|&index| &data.arsenal.items[index].recorded).collect();
    if names.is_empty() { return None; }
    let day = names.into_iter().filter_map(|name| data.used.get(name)).max();
    Some(match day.map(|day| today.saturating_sub(*day)) {
        None => tr("No recorded use"),
        Some(0) => tr("Used today"),
        Some(days) => trf("Used {days} d ago", &[("days", &days.to_string())]),
    })
}

/// Seconds the owner's clock is ahead of UTC.
fn offset() -> i64 {
    glib::DateTime::now_local().map_or(0, |now| now.utc_offset().as_seconds())
}

fn today() -> u64 {
    arsenal::used::local_day(wyss_console::native::store::now(), offset())
}

/// The same list for a linked phone.
pub fn for_phone() -> serde_json::Value {
    let (data, today) = (Data::load(), today());
    rows(&data, None).iter().flat_map(|(group, list)| list.iter().map(|row| serde_json::json!({
        "key": row.key, "name": row.name, "line": row.line, "group": group_label(group),
        "area": tree::find(group).map_or_else(|| group_label(group), |(area, _)| named(tree::TREE[area].en, tree::TREE[area].es)), "used": last_used(&data, row, today),
    })).collect::<Vec<_>>()).collect()
}

/// One entry for a linked phone: its sheet, or what its own file says of it.
pub fn sheet_for_phone(key: &str) -> Option<serde_json::Value> {
    let (data, today) = (Data::load(), today());
    let row = rows(&data, None).into_iter().flat_map(|(_, list)| list).find(|row| row.key == key)?;
    let sheet = sheet_of(&data, &row);
    Some(serde_json::json!({
        "name": row.name, "line": row.line, "used": last_used(&data, &row, today),
        "sections": sheet.map(|sheet| &sheet.sections).into_iter().flatten().collect::<Vec<_>>(),
        "description": sheet.is_none().then(|| data.arsenal.items[row.members[0]].description.clone()),
    }))
}

/// What moves with a row: a package goes whole, also what the agent filter hides.
fn moved_items<'a>(items: &'a [Item], row: &Row) -> Vec<&'a Item> {
    if row.package {
        items.iter().filter(|item| item.package.as_deref() == Some(row.name.as_str())).collect()
    } else {
        row.members.iter().map(|&index| &items[index]).collect()
    }
}

/// The group of an entry as a list to move it with. The choice is saved at once.
fn mover(content: &gtk::Box, data: &Rc<Data>, selection: &Selection, group: &str, row: &Row) -> gtk::DropDown {
    let groups: Vec<(&'static str, String)> = tree::TREE.iter().flat_map(|area| area.groups.iter().map(|group| (group.id, format!("{}: {}", named(area.en, area.es), named(group.en, group.es))))).collect();
    let now = tree::rank(group);
    // Without a group yet, the first line says so and is not a place to move to.
    let extra = usize::from(now.is_none());
    let unsorted = tr(t!("Unsorted"));
    let words: Vec<&str> = std::iter::once(unsorted.as_str()).filter(|_| extra == 1).chain(groups.iter().map(|(_, name)| name.as_str())).collect();
    let list = gtk::DropDown::from_strings(&words);
    list.add_css_class("group-choice");
    list.set_tooltip_text(Some(&tr("Move to another group")));
    list.update_property(&[gtk::accessible::Property::Label(&tr("Move to another group"))]);
    list.set_selected(now.unwrap_or(0) as u32);
    let entries: Vec<(String, String)> = moved_items(&data.arsenal.items, row).into_iter().map(|item| (item.key.clone(), short_description(item))).collect();
    // Workspace places a plugin by a key of its own when the file has one.
    let plugin = row.package.then(|| (format!("plugin/{}", row.name), row.line.clone()));
    let (content, selection, directory) = (content.downgrade(), selection.clone(), data.order_directory.clone());
    list.connect_selected_notify(move |list| {
        let Some(&(group, _)) = (list.selected() as usize).checked_sub(extra).and_then(|index| groups.get(index)) else { return };
        let (Some(root), Some(directory)) = (content.upgrade().and_then(|content| content.parent()).and_downcast::<gtk::Box>(), directory.clone()) else { return };
        list.set_sensitive(false);
        let (mut entries, plugin, selection, root) = (entries.clone(), plugin.clone(), selection.clone(), root.downgrade());
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                entries.extend(plugin.filter(|(key, _)| order::read_all(&directory).items.contains_key(key)));
                let entries: Vec<(&str, &str)> = entries.iter().map(|(key, text)| (key.as_str(), text.as_str())).collect();
                let moved = order::place(&directory, &entries, group).is_ok();
                if moved { let _ = library::synchronize(); }
                (Data::load(), moved)
            }).await;
            let (Some(root), Ok((data, moved))) = (root.upgrade(), result) else { return };
            if moved && let Some((area, _)) = tree::find(group) {
                selection.borrow_mut().open.extend([format!("area/{area}"), format!("group/{group}")]);
            }
            let screen = render_with(&root, data, selection);
            if !moved && let Some(status) = screen.prev_sibling().and_downcast::<gtk::Box>() {
                status.append(&label(&tr("Could not save the order."), "notice"));
            }
        });
    });
    list
}

/// A tree name in the interface language.
fn named(en: &str, es: &str) -> String {
    if i18n::lang() == Lang::Es { es.to_owned() } else { en.to_owned() }
}

fn group_label(id: &str) -> String {
    tree::find(id).map_or_else(|| tr(t!("Unsorted")), |(_, group)| named(group.en, group.es))
}

/// Where an area starts in a list of group ids in tree order: its key, its name and its groups.
fn areas<T>(groups: &[(String, T)]) -> Vec<(String, String, Vec<usize>)> {
    let mut areas: Vec<(String, String, Vec<usize>)> = Vec::new();
    for (index, (id, _)) in groups.iter().enumerate() {
        let (key, name) = match tree::find(id) {
            Some((area, _)) => (format!("area/{area}"), named(tree::TREE[area].en, tree::TREE[area].es)),
            None => (format!("area/{id}"), group_label(id)),
        };
        match areas.last_mut().filter(|last| last.0 == key) {
            Some(last) => last.2.push(index),
            None => areas.push((key, name, vec![index])),
        }
    }
    areas
}

/// One foldable heading with its count; it stays open or closed across redraws.
fn fold(name: &str, count: usize, key: String, selection: &Selection) -> gtk::Expander {
    let head = horizontal(8);
    head.append(&single_line(name, "fold-title"));
    head.append(&single_line(&count.to_string(), "hint"));
    let fold = gtk::Expander::builder().label_widget(&head).expanded(selection.borrow().open.contains(&key)).build();
    fold.add_css_class("theme-fold");
    let selected = selection.clone();
    fold.connect_expanded_notify(move |fold| {
        let mut view = selected.borrow_mut();
        if fold.is_expanded() { view.open.insert(key.clone()); } else { view.open.remove(&key); }
    });
    fold
}

/// The group of a use case: where most of its options are placed; a tie goes to the earlier group.
fn case_group(case: &Case, placed: &BTreeMap<&str, &str>) -> String {
    let mut votes: BTreeMap<usize, (usize, &str)> = BTreeMap::new();
    for option in &case.options {
        if let Some(id) = placed.get(option.key.as_str()) && let Some(rank) = tree::rank(id) {
            votes.entry(rank).or_insert((0, id)).0 += 1;
        }
    }
    votes.into_iter().max_by_key(|(rank, (count, _))| (*count, usize::MAX - rank)).map_or_else(|| tree::UNSORTED.to_owned(), |(_, (_, id))| id.to_owned())
}

fn chip(text: &str) -> gtk::Label {
    let chip = label(text, "chip");
    chip.set_wrap(false);
    chip
}

/// A row's sheet: its own, or for a package its first entry's, the one the package is named for.
fn sheet_of<'a>(data: &'a Data, row: &Row) -> Option<&'a Sheet> {
    data.sheets.get(&row.key).or_else(|| data.sheets.get(&data.arsenal.items[row.members[0]].key))
}

/// Sheet text as Pango markup: everything escaped, then `code` and **bold** marked.
fn markup(text: &str) -> String {
    let mut out = String::new();
    let (mut code, mut bold) = (false, false);
    let mut rest = text;
    while let Some(at) = rest.find(['`', '*']) {
        let (marker, len) = if rest[at..].starts_with("**") { ("b", 2) } else if rest[at..].starts_with('`') { ("tt", 1) } else { out.push_str(&glib::markup_escape_text(&rest[..=at])); rest = &rest[at + 1..]; continue };
        out.push_str(&glib::markup_escape_text(&rest[..at]));
        let open = if marker == "b" { &mut bold } else { &mut code };
        out.push_str(if *open { if marker == "b" { "</b>" } else { "</tt>" } } else if marker == "b" { "<b>" } else { "<tt>" });
        *open = !*open;
        rest = &rest[at + len..];
    }
    out.push_str(&glib::markup_escape_text(rest));
    if code { out.push_str("</tt>"); }
    if bold { out.push_str("</b>"); }
    out
}

fn rich(text: &str, class: &str) -> gtk::Label {
    let line = label("", class);
    line.set_markup(&markup(text));
    line
}

/// One section of a sheet: its heading, then its paragraph, list, steps or table.
fn show_section(parent: &gtk::Box, section: &sheet::Section) {
    parent.append(&label(&section.heading, "detail-head"));
    if let Some(text) = &section.text { parent.append(&rich(text, "detail-text")); }
    for item in &section.items { parent.append(&rich(&format!("•  {item}"), "detail-text")); }
    for (number, step) in section.steps.iter().enumerate() { parent.append(&rich(&format!("{}.  {step}", number + 1), "detail-text")); }
    if section.rows.is_empty() { return; }
    let grid = gtk::Grid::new();
    grid.add_css_class("sheet-table");
    grid.set_overflow(gtk::Overflow::Hidden);
    let width = section.rows[0].len() as i32;
    let mut line = 0;
    if !section.columns.is_empty() {
        for (column, name) in section.columns.iter().enumerate() {
            let head = label(name, "sheet-column");
            if column > 0 { head.add_css_class("sheet-next"); }
            grid.attach(&head, column as i32, line, 1, 1);
        }
        line += 1;
    }
    for row in &section.rows {
        if row[1..].iter().all(String::is_empty) && width > 1 {
            grid.attach(&rich(&row[0], "sheet-group"), 0, line, width, 1);
        } else {
            for (column, cell) in row.iter().enumerate() {
                let text = rich(cell, "sheet-cell");
                text.add_css_class(if column == 0 { "sheet-first" } else { "sheet-next" });
                text.set_hexpand(column as i32 == width - 1);
                grid.attach(&text, column as i32, line, 1, 1);
            }
        }
        line += 1;
    }
    parent.append(&grid);
}

/// The Arsenal: each use case with the entries that can do it, how each is called and what it
/// hands back, and which one to use. A choice is saved at once; the next launch follows it.
fn use_cases(data: &Rc<Data>, selection: &Selection) -> gtk::ScrolledWindow {
    let page = vertical(8);
    page.add_css_class("detail");
    page.add_css_class("cases");
    if data.cases.is_empty() {
        let empty = label(&tr("No use cases yet."), "detail-empty");
        empty.set_vexpand(true);
        page.append(&empty);
    }
    let placed: BTreeMap<&str, &str> = data.arsenal.themes.iter()
        .flat_map(|theme| theme.bands.iter().flat_map(|band| &band.items).map(|&index| (data.arsenal.items[index].key.as_str(), theme.name.as_str())))
        .collect();
    let mut groups: Vec<(String, Vec<&Case>)> = Vec::new();
    for case in &data.cases {
        let id = case_group(case, &placed);
        match groups.iter_mut().find(|(name, _)| *name == id) {
            Some((_, list)) => list.push(case),
            None => groups.push((id, vec![case])),
        }
    }
    groups.sort_by_key(|(id, _)| tree::rank(id).unwrap_or(usize::MAX));
    // Everything starts folded: the whole list open is too long to read.
    for (area_key, area_name, inside_area) in areas(&groups) {
    let count = inside_area.iter().map(|&index| groups[index].1.len()).sum();
    let area = fold(&area_name, count, format!("arsenal/{area_key}"), selection);
    area.add_css_class("area-fold");
    area.add_css_class("case-fold");
    let area_box = vertical(0);
    area_box.add_css_class("area-content");
    for &group_index in &inside_area {
        let (id, cases_here) = &groups[group_index];
        let fold = fold(&group_label(id), cases_here.len(), format!("arsenal/group/{id}"), selection);
        fold.add_css_class("case-fold");
        fold.add_css_class("group-fold");
        let grid = gtk::Grid::new();
        grid.add_css_class("sheet-table");
        grid.set_overflow(gtk::Overflow::Hidden);
        for (column, name) in [tr("Use case"), tr("Tool"), tr("Command"), tr("Delivers"), tr("Use")].iter().enumerate() {
            let head = label(name, "sheet-column");
            if column > 0 { head.add_css_class("sheet-next"); }
            grid.attach(&head, column as i32, 0, 1, 1);
        }
        let mut line = 1;
        // Each case reads as one block: its rows share a shade, alternating, and a firmer line
        // opens it.
        for (number, &case) in cases_here.iter().enumerate() {
            let shade = |cell: &gtk::Widget, first: bool| {
                if number % 2 == 1 { cell.add_css_class("case-alt"); }
                if first && number > 0 { cell.add_css_class("case-start"); }
            };
            let title = label(&case.title, "sheet-cell");
            title.add_css_class("sheet-first");
            title.add_css_class("case-title");
            title.set_valign(gtk::Align::Fill);
            shade(title.upcast_ref(), true);
            grid.attach(&title, 0, line, 1, case.options.len() as i32);
            let used = cases::used(case, &data.chosen.borrow()).map(|choice| choice.key.clone());
            let mut radios: Option<gtk::CheckButton> = None;
            for (index, option) in case.options.iter().enumerate() {
                let name = option.key.split_once('/').map_or(option.key.as_str(), |(_, name)| name);
                let cells = [label(name, "sheet-cell"), rich(&format!("`{}`", option.command), "sheet-cell"), label(&option.delivers, "sheet-cell")];
                for (column, cell) in cells.iter().enumerate() {
                    cell.add_css_class("sheet-next");
                    shade(cell.upcast_ref(), index == 0);
                    cell.set_hexpand(column == 2);
                    grid.attach(cell, column as i32 + 1, line + index as i32, 1, 1);
                }
                let pick = gtk::CheckButton::new();
                pick.add_css_class("sheet-cell");
                pick.add_css_class("sheet-next");
                shade(pick.upcast_ref(), index == 0);
                pick.set_group(radios.as_ref());
                pick.set_active(used.as_deref() == Some(option.key.as_str()));
                pick.set_sensitive(case.options.len() > 1);
                pick.set_tooltip_text(Some(&trf("Use {name} for this", &[("name", name)])));
                if radios.is_none() { radios = Some(pick.clone()); }
                let (data, case, key) = (data.clone(), case.clone(), option.key.clone());
                pick.connect_toggled(move |pick| {
                    if !pick.is_active() { return; }
                    let Some(directory) = data.order_directory.as_deref() else { return };
                    if cases::choose(directory, &case, Some(&key)).is_ok() {
                        data.chosen.borrow_mut().insert(case.id.clone(), Chosen { key: key.clone(), title: case.title.clone() });
                    }
                });
                grid.attach(&pick, 4, line + index as i32, 1, 1);
            }
            line += case.options.len() as i32;
        }
        if id == tree::UNSORTED {
            area_box.append(&grid);
        } else {
            fold.set_child(Some(&grid));
            area_box.append(&fold);
        }
    }
    area.set_child(Some(&area_box));
    page.append(&area);
    }
    gtk::ScrolledWindow::builder().child(&page).hscrollbar_policy(gtk::PolicyType::Never).vscrollbar_policy(gtk::PolicyType::External).hexpand(true).vexpand(true).build()
}

/// The card of one row. Every entry follows the same order: what it is, where it runs, what it
/// does, how it is called.
fn detail(parent: &gtk::Box, data: &Rc<Data>, content: &gtk::Box, selection: &Selection, group: &str, row: &Row) {
    clear(parent);
    let items = &data.arsenal.items;
    let first = &items[row.members[0]];
    parent.append(&label(&row.name, "detail-name"));
    // Without a summary the line would repeat the description below.
    if row.package || first.summary.is_some() || sheet_of(data, row).is_some() { parent.append(&label(&row.line, "detail-line")); }
    let chips = horizontal(6);
    chips.append(&mover(content, data, selection, group, row));
    let tools: BTreeSet<&str> = row.members.iter().flat_map(|&index| items[index].tools.iter()).map(|tool| tool_name(tool)).collect();
    chips.append(&chip(&tools.into_iter().collect::<Vec<_>>().join(", ")));
    chips.append(&chip(&tr(if row.package { t!("Package") } else { item_kind_label(&first.kind) })));
    if let Some(used) = last_used(data, row, today()) { chips.append(&chip(&used)); }
    for tool in &first.off { chips.append(&chip(&trf("Off in {tool}", &[("tool", tool_name(tool))]))); }
    if let Some(sheet) = sheet_of(data, row) {
        parent.append(&chips);
        for section in &sheet.sections { show_section(parent, section); }
        return;
    }
    chips.append(&chip(&tr("No sheet yet")));
    parent.append(&chips);
    if row.package {
        parent.append(&label(&tr("Commands"), "detail-head"));
        let names: Vec<&str> = if row.members.len() == 1 && !first.uses.is_empty() { first.uses.iter().map(String::as_str).collect() } else { row.members.iter().map(|&index| items[index].name.as_str()).collect() };
        for name in names { parent.append(&label(name, "source")); }
        return;
    }
    parent.append(&label(&tr("What it does"), "detail-head"));
    let guide_indices: Vec<usize> = data.guide.as_ref().map(|(guide, _)| guide.entries.iter().enumerate().filter(|(_, entry)| format!("{}/{}", entry.kind, entry.name) == first.key).map(|(index, _)| index).collect()).unwrap_or_default();
    if guide_indices.is_empty() {
        parent.append(&label(&short_description(first), ""));
        for origin in &first.origins { parent.append(&label(origin, "source")); }
    } else {
        explain(parent, data, &guide_indices);
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Page {
    /// The library, by group.
    #[default]
    Everything,
    /// The use cases and the entry chosen for each.
    Tasks,
    Usage,
}

#[derive(Default)]
struct View {
    page: Page,
    usage: usage::Choice,
    item: Option<String>,
    tool: Option<String>,
    open: BTreeSet<String>,
}

type Selection = Rc<RefCell<View>>;

fn fill(content: &gtk::Box, data: &Rc<Data>, selection: &Selection) {
    clear(content);
    let Some((guide, _)) = &data.guide else { content.append(&label(&tr("The skills on disk could not be read."), "notice")); return; };
    if guide.truncated { content.append(&label(&tr("A folder holds more than is read: the lists are incomplete."), "notice")); }
    let page = selection.borrow().page;
    match page {
        Page::Everything => {}
        Page::Tasks => { content.append(&use_cases(data, selection)); return; }
        Page::Usage => { content.append(&usage::page(data, content, selection)); return; }
    }
    let tool = selection.borrow().tool.clone();
    let themes = Rc::new(rows(data, tool.as_deref()));
    let list = vertical(0);
    list.add_css_class("theme-list");
    if let Some(filter) = agent_filter(content, data, selection) { list.append(&filter); }
    let card = vertical(8);
    card.add_css_class("detail");
    let current: Rc<RefCell<Option<glib::WeakRef<gtk::Button>>>> = Rc::default();
    let chosen = selection.borrow().item.clone();
    let mut found = false;
    let today = today();
    for (area_key, area_name, inside_area) in areas(&themes) {
    let count = inside_area.iter().map(|&index| themes[index].1.len()).sum();
    let area = fold(&area_name, count, area_key, selection);
    area.add_css_class("area-fold");
    let area_box = vertical(0);
    area_box.add_css_class("area-content");
    for &theme_index in &inside_area {
        let (theme, theme_rows) = &themes[theme_index];
        let fold = fold(&group_label(theme), theme_rows.len(), format!("group/{theme}"), selection);
        fold.add_css_class("group-fold");
        let inside = vertical(0);
        inside.add_css_class("fold-content");
        for (row_index, row) in theme_rows.iter().enumerate() {
            let line = vertical(0);
            let head = horizontal(8);
            let name = single_line(&row.name, "row-name");
            name.set_hexpand(true);
            head.append(&name);
            if let Some(used) = last_used(data, row, today) {
                let used = label(&used, "row-used");
                used.set_wrap(false);
                head.append(&used);
            }
            line.append(&head);
            line.append(&single_line(&row.line, "row-line"));
            let entry = gtk::Button::builder().child(&line).build();
            entry.add_css_class("arsenal-row");
            if row.members.iter().all(|&index| !data.arsenal.items[index].off.is_empty()) { entry.add_css_class("off"); }
            if chosen.as_deref() == Some(row.key.as_str()) {
                found = true;
                entry.add_css_class("current");
                *current.borrow_mut() = Some(entry.downgrade());
                detail(&card, data, content, selection, theme, row);
            }
            let (data, themes, selected, current, card, content) = (data.clone(), themes.clone(), selection.clone(), current.clone(), card.downgrade(), content.downgrade());
            entry.connect_clicked(move |entry| {
                let (theme, theme_rows) = &themes[theme_index];
                let row = &theme_rows[row_index];
                selected.borrow_mut().item = Some(row.key.clone());
                if let Some(previous) = current.borrow().as_ref().and_then(glib::WeakRef::upgrade) { previous.remove_css_class("current"); }
                entry.add_css_class("current");
                *current.borrow_mut() = Some(entry.downgrade());
                if let (Some(card), Some(content)) = (card.upgrade(), content.upgrade()) { detail(&card, &data, &content, &selected, theme, row); }
            });
            inside.append(&entry);
        }
        if theme == tree::UNSORTED {
            area_box.append(&inside);
        } else {
            fold.set_child(Some(&inside));
            area_box.append(&fold);
        }
    }
    area.set_child(Some(&area_box));
    list.append(&area);
    }
    if !found {
        let empty = label(&tr("Choose an entry from the list."), "detail-empty");
        empty.set_halign(gtk::Align::Center);
        empty.set_valign(gtk::Align::Center);
        empty.set_vexpand(true);
        empty.set_margin_start(260);
        card.append(&empty);
    }
    let selected = selection.clone();
    content.append(&sidebar(&scroll(&list), &scroll(&card), &tr("Groups"), move || selected.borrow().item.is_none()).0);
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

fn metadata_preview(offer: &Incoming) -> gtk::Expander {
    let preview = gtk::Expander::new(Some(&tr("Preview received metadata")));
    let offer = offer.clone();
    preview.connect_expanded_notify(move |preview| {
        if !preview.is_expanded() {
            return;
        }
        let content = vertical(4);
        content.append(&label(&tr("Reading…"), "hint"));
        preview.set_child(Some(&content));
        let weak = content.downgrade();
        let offer = offer.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || library::metadata_preview(&offer)).await;
            let Some(content) = weak.upgrade() else { return; };
            clear(&content);
            let Ok(Some(details)) = result else {
                content.append(&label(&tr("The preview changed or could not be read. Refresh the Arsenal and try again."), "notice"));
                return;
            };
            content.append(&label(
                &trf(
                    "{added} added · {changed} changed · {removed} removed",
                    &[
                        ("added", &details.added.to_string()),
                        ("changed", &details.changed.to_string()),
                        ("removed", &details.removed.to_string()),
                    ],
                ),
                "hint",
            ));
            if !details.entries.is_empty() {
                let text = gtk::TextView::builder()
                    .editable(false)
                    .cursor_visible(false)
                    .monospace(true)
                    .wrap_mode(gtk::WrapMode::WordChar)
                    .build();
                text.update_property(&[gtk::accessible::Property::Label(&tr("Received metadata entries"))]);
                text.buffer().set_text(&details.entries);
                let scroll = gtk::ScrolledWindow::builder()
                    .child(&text)
                    .propagate_natural_height(true)
                    .max_content_height(180)
                    .build();
                content.append(&scroll);
            }
            if details.omitted > 0 {
                content.append(&label(
                    &trf("{count} more entries in the file", &[("count", &details.omitted.to_string())]),
                    "hint",
                ));
            }
        });
    });
    preview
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
        if change.kind == "metadata" {
            card.append(&metadata_preview(change));
        }
        let actions = horizontal(8);
        let copy = change.kind == "metadata" && change.change == "conflict_copy";
        let accept_label = if copy { t!("Keep private copy") } else { t!("Accept") };
        for (key, accept) in [(accept_label, true), (t!("Refuse"), false)] {
            let action = button(key, "compact-action");
            action.update_property(&[gtk::accessible::Property::Label(&trf(
                if accept && copy {
                    t!("Keep a private copy of {name} from {host}")
                } else if accept {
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
    let host = nix::port::hostname();
    sync::read_status(&paths, host.trim())
}

fn watch_incoming(root: &gtk::Box, inbox: &gtk::Box, device: String, generation: u64) {
    let (root, inbox) = (root.downgrade(), inbox.downgrade());
    glib::spawn_future_local(async move {
        let mut stamp = None;
        loop {
            glib::timeout_future_seconds(15).await;
            let (Some(page), Some(_)) = (root.upgrade(), inbox.upgrade()) else {
                break;
            };
            if !page.is_mapped() {
                continue;
            }
            drop(page);
            let Ok((next_stamp, changes)) =
                gio::spawn_blocking(move || library::sync_if_changed(stamp.take())).await
            else {
                break;
            };
            stamp = next_stamp;
            let Some(update) = changes else { continue; };
            let (Some(page), Some(slot)) = (root.upgrade(), inbox.upgrade()) else {
                break;
            };
            let refresh = SHOWN.with(|shown| {
                let mut shown = shown.borrow_mut();
                let Some(shown) = shown.as_mut() else { return model::SyncRefresh::None; };
                let refresh = model::sync_refresh(
                    generation, update.generation, &shown.incoming, &update.incoming,
                );
                if refresh == model::SyncRefresh::Inbox {
                    shown.incoming = update.incoming.clone();
                }
                refresh
            });
            match refresh {
                model::SyncRefresh::Arsenal => {
                    let result = gio::spawn_blocking(Data::load).await;
                    if slot.parent().is_some()
                        && let Ok(data) = result
                    {
                        render(&page, data);
                        break;
                    }
                }
                model::SyncRefresh::Inbox => {
                    clear(&slot);
                    if let Some(section) = received(&page, &update.incoming, &device) {
                        slot.append(&section);
                    }
                }
                model::SyncRefresh::None => {}
            }
        }
    });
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
    let caption = single_line(&status, "hint");
    caption.set_hexpand(true);
    caption.set_xalign(1.0);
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

pub(super) fn find_claude() -> Option<PathBuf> {
    std::env::var_os("PATH")?.to_string_lossy().split(':')
        .map(PathBuf::from).map(|dir| dir.join("claude"))
        .find(|path| path.is_file())
}

/// Orders what is new, showing it inside `button`. Returns the flag that cancels it.
fn start_order(root: &gtk::Box, data: &Rc<Data>, status: &gtk::Box, button: &gtk::Button) -> Option<Arc<AtomicBool>> {
    let Some(directory) = data.order_directory.clone() else {
        status.append(&label(&tr("Could not save the order."), "notice"));
        return None;
    };
    let Some(executable) = find_claude() else {
        status.append(&label(&tr("Claude Code could not be started."), "notice"));
        return None;
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let handle = cancel.clone();
    let busy = horizontal(8);
    let spinner = gtk::Spinner::new();
    spinner.start();
    busy.append(&spinner);
    busy.append(&single_line(&tr("Ordering…"), ""));
    busy.append(&single_line("✕", "hint"));
    button.set_child(Some(&busy));
    button.set_tooltip_text(Some(&tr("Cancel")));
    let arsenal = data.arsenal.clone();
    let language = if i18n::lang() == Lang::Es { "es" } else { "en" };
    let root = root.downgrade();
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || {
            let result = order::run(&directory, &arsenal, language, &cancel, &ClaudeRunner { executable });
            if result.is_ok() {
                let _ = library::synchronize();
            }
            result
        }).await;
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
            // The line above the two columns: inside them it would be squeezed into a third one.
            if let Some(status) = screen.prev_sibling().and_downcast::<gtk::Box>() {
                status.append(&label(&tr(message), "notice"));
            }
        }
    });
    Some(handle)
}

fn refresh(content: &glib::WeakRef<gtk::Box>, data: &Rc<Data>, selection: &Selection) {
    if let Some(content) = content.upgrade() {
        fill(&content, data, selection);
    }
}

/// The page's top bar, like the terminal's: the title, and the window's buttons at the end. Dragging
/// it moves the window.
/// The views of the Arsenal as tabs: everything by group, what to use for each task, or what was
/// used. `aside` is told which one is on.
fn view_tabs(data: &Rc<Data>, content: &gtk::Box, selection: &Selection, aside: impl Fn(Page) + 'static) -> gtk::Box {
    let row = horizontal(0);
    let current = selection.borrow().page;
    let aside = Rc::new(aside);
    aside(current);
    let mut first: Option<gtk::ToggleButton> = None;
    for (page, name) in [(Page::Everything, t!("Everything")), (Page::Tasks, t!("By task")), (Page::Usage, t!("By use"))] {
        let tab = gtk::ToggleButton::with_label(&tr(name));
        tab.add_css_class("tab");
        match &first {
            Some(first) => tab.set_group(Some(first)),
            None => first = Some(tab.clone()),
        }
        tab.set_active(page == current);
        let (content, data, selection, aside) = (content.downgrade(), data.clone(), selection.clone(), aside.clone());
        tab.connect_toggled(move |tab| {
            if !tab.is_active() || selection.borrow().page == page { return; }
            selection.borrow_mut().page = page;
            data.used_codex.take(); // read again on entering
            aside(page);
            refresh(&content, &data, &selection);
        });
        row.append(&tab);
    }
    row
}

/// Which agent's entries the list shows: all, or one. Buttons rather than a menu: a menu opens
/// outside the list and would fold it.
fn agent_filter(content: &gtk::Box, data: &Rc<Data>, selection: &Selection) -> Option<gtk::Box> {
    let tools: BTreeSet<String> = data.arsenal.items.iter().flat_map(|item| item.tools.iter().cloned()).collect();
    if tools.len() < 2 { return None; }
    let row = horizontal(0);
    row.add_css_class("linked");
    row.add_css_class("agent-filter");
    row.set_homogeneous(true);
    let current = selection.borrow().tool.clone();
    let mut first: Option<gtk::ToggleButton> = None;
    for tool in std::iter::once(None).chain(tools.into_iter().map(Some)) {
        let button = gtk::ToggleButton::with_label(&tool.as_deref().map_or_else(|| tr("All"), |tool| tool_name(tool).to_owned()));
        match &first {
            Some(first) => button.set_group(Some(first)),
            None => first = Some(button.clone()),
        }
        button.set_active(tool == current);
        let (content, data, selection) = (content.downgrade(), data.clone(), selection.clone());
        button.connect_toggled(move |button| {
            if !button.is_active() { return; }
            {
                let mut view = selection.borrow_mut();
                view.tool = tool.clone();
                // The list stays open to show what the filter left.
                view.item = None;
            }
            // After this click: the rebuild drops the button being handled.
            let (content, data, selection) = (content.clone(), data.clone(), selection.clone());
            glib::idle_add_local_once(move || refresh(&content, &data, &selection));
        });
        row.append(&button);
    }
    Some(row)
}

fn render(root: &gtk::Box, data: Data) -> gtk::Box {
    render_with(root, data, Rc::default())
}

/// Draws the page keeping what was chosen and unfolded.
fn render_with(root: &gtk::Box, data: Data, selection: Selection) -> gtk::Box {
    let drawn = Instant::now();
    clear(root);
    SHOWN.with(|shown| *shown.borrow_mut() = Some(data.shown()));
    let data = Rc::new(data);
    let content = horizontal(24);
    content.add_css_class("content");
    content.set_vexpand(true);
    root.append(&header("Arsenal"));
    let actions = horizontal(8);
    actions.add_css_class("arsenal-controls");
    let order_button = button(if data.has_order { t!("Order new entries") } else { t!("Order my arsenal") }, "action");
    let status = horizontal(8);
    status.add_css_class("order-status");
    let root_weak = root.downgrade();
    let data_for_order = data.clone();
    let status_weak = status.downgrade();
    // While an ordering runs, the same button cancels it.
    let running: Rc<RefCell<Option<Arc<AtomicBool>>>> = Rc::default();
    order_button.connect_clicked(move |button| {
        if let Some(cancel) = running.borrow().as_ref() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
            return;
        }
        if let (Some(root), Some(status)) = (root_weak.upgrade(), status_weak.upgrade()) {
            *running.borrow_mut() = start_order(&root, &data_for_order, &status, button);
        }
    });
    let library = library_bar(root, data.library.as_ref());
    let order = usage::order(&data, &content, &selection);
    // Placed entries stay where they are: without new ones there is nothing to order.
    let pending = data.arsenal.themes.iter().any(|theme| theme.name == tree::UNSORTED
        && theme.bands.iter().flat_map(|band| &band.items).any(|&index| data.arsenal.items[index].kind == "skill"));
    let sorts = pending || !data.has_order;
    let sorting = horizontal(8);
    let (bar, sort, switch) = (library.clone(), sorting.clone(), order.clone());
    actions.append(&view_tabs(&data, &content, &selection, move |page| {
        bar.set_visible(page != Page::Usage);
        sort.set_visible(sorts && page != Page::Usage);
        switch.set_visible(page == Page::Usage);
    }));
    actions.append(&library);
    actions.append(&order);
    order_button.set_halign(gtk::Align::End);
    order_button.set_visible(pending);
    actions.append(&sorting);
    sorting.append(&order_button);
    if !data.has_order { sorting.append(&single_line(&tr("Uses your agent."), "hint")); }
    root.append(&actions);
    let inbox = vertical(0);
    if let Some(section) = received(root, &data.incoming, &data.device) {
        inbox.append(&section);
    }
    root.append(&inbox);
    watch_incoming(root, &inbox, data.device.clone(), data.sync_generation);
    root.append(&enroll_line(root, &selection));
    root.append(&status);
    fill(&content, &data, &selection);
    root.append(&content);
    timing("ars:draw", drawn);
    content
}

/// The skill being described now, or the ones still without a sheet and the way to write them. Draws
/// the page again, with what was open, when there is something new to show.
fn enroll_line(root: &gtk::Box, selection: &Selection) -> gtk::Box {
    let line = horizontal(8);
    line.add_css_class("order-status");
    let text = label("", "hint");
    let write = button(t!("Write it"), "action");
    write.connect_clicked(|_| enroll::retry());
    line.append(&text);
    line.append(&write);
    let drawn = enroll::state().written;
    let show = move |line: &gtk::Box, state: &enroll::State| {
        let (words, waits) = match &state.working {
            Some(name) => (trf("Writing the sheet of {name}…", &[("name", name)]), false),
            None => (trf("Without a sheet: {names}.", &[("names", &state.waiting.join(", "))]), true),
        };
        text.set_text(&words);
        write.set_visible(waits);
        line.set_visible(!waits || !state.waiting.is_empty());
    };
    show(&line, &enroll::state());
    let (weak, root, selection) = (line.downgrade(), root.downgrade(), selection.clone());
    glib::timeout_add_seconds_local(1, move || {
        let (Some(line), Some(root)) = (weak.upgrade(), root.upgrade()) else { return glib::ControlFlow::Break };
        if line.parent().is_none() { return glib::ControlFlow::Break; }
        let state = enroll::state();
        show(&line, &state);
        if state.written == drawn || !root.is_mapped() { return glib::ControlFlow::Continue; }
        let (weak, selection) = (weak.clone(), selection.clone());
        glib::spawn_future_local(async move {
            let Ok(data) = gio::spawn_blocking(Data::load).await else { return };
            if weak.upgrade().is_some_and(|line| line.parent().is_some()) { render_with(&root, data, selection); }
        });
        glib::ControlFlow::Break
    });
    line
}

pub fn build() -> gtk::Box {
    let root = vertical(0);
    root.add_css_class("arsenal");
    root.append(&label(&tr("Reading…"), "hint"));
    let weak = root.downgrade();
    glib::spawn_future_local(async move {
        match gio::spawn_blocking(|| {
            let _ = library::synchronize();
            Data::load()
        }).await {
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
    root.append(&crate::settings::heading(t!("Synchronization"), None));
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
    use super::*;

    fn item(name: &str, package: Option<&str>, tool: &str) -> Item {
        Item {
            key: format!("skill/{name}"),
            kind: "skill".into(),
            name: name.into(),
            description: format!("{name} text"),
            origins: BTreeSet::new(),
            summary: None,
            tools: BTreeSet::from([tool.to_owned()]),
            off: BTreeSet::new(),
            package: package.map(str::to_owned),
            uses: Vec::new(),
            recorded: if tool == "claude_code" { BTreeSet::from([name.to_owned()]) } else { BTreeSet::new() },
        }
    }

    #[test]
    fn markup_escapes_and_marks_code_and_bold() {
        assert_eq!(markup("use `a<b>` **now** & 2*3"), "use <tt>a&lt;b&gt;</tt> <b>now</b> &amp; 2*3");
        assert_eq!(markup("open `x"), "open <tt>x</tt>");
    }

    #[test]
    fn plain_drops_the_agent_trigger_and_keeps_text_without_one() {
        assert_eq!(plain("Audit web accessibility. Use when asked to \"a11y audit\"."), "Audit web accessibility.");
        assert_eq!(plain("Chuletario por intención. Úsalo cuando el usuario diga X"), "Chuletario por intención.");
        assert_eq!(plain("Use when asked to fix layout."), "Use when asked to fix layout.");
        assert_eq!(plain("Tests with pytest"), "Tests with pytest");
    }

    #[test]
    fn a_package_is_one_row_in_the_theme_holding_most_of_it_and_the_tool_filters() {
        let band = |items: Vec<usize>| data::Band { task: None, items };
        let arsenal = Arsenal {
            items: vec![item("b", None, "codex"), item("p1", Some("pack"), "claude_code"), item("p2", Some("pack"), "claude_code"), item("p3", Some("pack"), "codex"), item("a", None, "claude_code")],
            themes: vec![
                data::Theme { name: "git".into(), bands: vec![band(vec![0, 1, 4])] },
                data::Theme { name: "frontend".into(), bands: vec![band(vec![2, 3])] },
            ],
        };
        let data = Data { device: String::new(), sync_generation: 0, incoming: Vec::new(), library: None, arsenal, guide: None, order_directory: None, sheets: BTreeMap::new(), cases: Vec::new(), chosen: RefCell::default(), used: BTreeMap::from([("a".into(), 7), ("p2".into(), 10)]), used_codex: RefCell::default(), has_order: true };
        let names = |tool| rows(&data, tool).into_iter().map(|(theme, list)| (theme, list.into_iter().map(|row| row.name).collect::<Vec<_>>())).collect::<Vec<_>>();
        assert_eq!(names(None), [("frontend".to_owned(), vec!["pack".to_owned()]), ("git".to_owned(), vec!["a".to_owned(), "b".to_owned()])]);
        assert_eq!(rows(&data, None)[0].1[0].members, [1, 2, 3]);
        let used: Vec<_> = rows(&data, None).iter().flat_map(|(_, list)| list).map(|row| last_used(&data, row, 10)).collect();
        assert_eq!(used, [Some(tr("Used today")), Some(trf("Used {days} d ago", &[("days", "3")])), None], "pack, a, and b that only Codex has");
        assert_eq!(names(Some("codex")), [("frontend".to_owned(), vec!["pack".to_owned()]), ("git".to_owned(), vec!["b".to_owned()])]);
        let filtered = rows(&data, Some("codex"));
        assert_eq!(filtered[0].1[0].members, [3]);
        let moved: Vec<_> = moved_items(&data.arsenal.items, &filtered[0].1[0]).into_iter().map(|item| item.name.as_str()).collect();
        assert_eq!(moved, ["p1", "p2", "p3"], "a package moves whole, with the filter on too");
    }

    #[test]
    fn a_use_case_goes_where_most_of_its_options_are() {
        let option = |key: &str| cases::Choice { key: key.into(), command: "x".into(), delivers: "y".into() };
        let case = |keys: &[&str]| Case { id: "c".into(), group: "UX".into(), title: "t".into(), options: keys.iter().map(|key| option(key)).collect() };
        let placed = BTreeMap::from([("skill/a", "git"), ("skill/b", "testing"), ("skill/c", "testing")]);
        assert_eq!(case_group(&case(&["skill/a", "skill/b", "skill/c"]), &placed), "testing");
        assert_eq!(case_group(&case(&["skill/a", "skill/b"]), &placed), "testing");
        assert_eq!(case_group(&case(&["skill/missing"]), &placed), "Unsorted");
    }
}
