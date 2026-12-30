//! The files of the project of the terminal in use, as a map: by feature and by layer, with what
//! uses what, next to their folders. A file is read here and written in the terminal by its name.
mod canvas;
mod reader;
mod tree;

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::personalization::{button, clear, horizontal, label, scroll, single_line, vertical};
use crate::report::Context;
use crate::t;
use canvas::{Canvas, Hit, files_count, group_name, layer_name};
use gtk::{gdk, gio, glib, prelude::*};
use reader::{Reader, Text};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use tree::{Click, Look, Tree};
use wyss_console::project::map::scene::{Choice, Key, Kind, Mark, Picked, Rect, Scene, View, key_files};
use wyss_console::project::map::{self, GroupKind, LAYERS, Map, Since, Stamp, Zone};
use wyss_console::project::{self, Project};

pub const CSS: &str = include_str!("explorer.css");
const REFRESH: Duration = Duration::from_secs(3);
/// More rows than this in a list are not read by anybody.
const MOST_ROWS: usize = 200;

#[derive(Clone, PartialEq)]
struct Seen {
    project: Project,
    since: usize,
    stamp: Stamp,
}

struct Page {
    name: gtk::Label,
    features: gtk::DropDown,
    search: gtk::SearchEntry,
    since: gtk::DropDown,
    legend: gtk::Box,
    write_marked: gtk::Button,
    /// The page without a project, or with it.
    stack: gtk::Stack,
    empty: gtk::Label,
    tree: Rc<Tree>,
    canvas: Rc<Canvas>,
    views: [gtk::Button; 2],
    all_layers: gtk::Button,
    layers: Vec<gtk::Button>,
    layer_bar: gtk::Box,
    side: gtk::ScrolledWindow,
    side_list: gtk::Box,
    split: gtk::Paned,
    reader_box: gtk::Box,
    reader: Rc<Reader>,
    reader_body: gtk::Box,
    reader_path: gtk::Label,
    code: gtk::Button,
    changes: gtk::Button,
    mark: gtk::Button,

    map: RefCell<Rc<Map>>,
    choice: RefCell<Choice>,
    /// The features of the list, in its order.
    listed: RefCell<Vec<usize>>,
    marked: RefCell<BTreeSet<String>>,
    /// The file in the reader, and whether its changes are shown.
    reading: Cell<Option<(usize, bool)>>,
    /// How many times something was opened: an answer to an older one is late.
    asked: Cell<usize>,
    seen: RefCell<Option<Seen>>,
    cwd: RefCell<Option<PathBuf>>,
    busy: Cell<bool>,
    /// The page changes its own controls.
    quiet: Cell<bool>,
    context: Box<dyn Fn() -> Context>,
    write: Box<dyn Fn(String)>,
}

fn tool(icon: Icon, tip: &str) -> gtk::Button {
    let b = gtk::Button::builder().child(&icons::widget(icon, 17)).tooltip_text(tip).valign(gtk::Align::Center).build();
    b.add_css_class("explorer-tool");
    b.update_property(&[gtk::accessible::Property::Label(tip)]);
    b
}

fn switch(main: bool) -> gtk::Box {
    let b = horizontal(0);
    b.add_css_class("explorer-switch");
    if main { b.add_css_class("main") }
    b.set_valign(gtk::Align::Start);
    b
}

fn on(button: &gtk::Button, on: bool) {
    if on { button.add_css_class("on") } else { button.remove_css_class("on") }
    button.update_state(&[gtk::accessible::State::Pressed(if on { gtk::AccessibleTristate::True } else { gtk::AccessibleTristate::False })]);
}

/// A path without the folders that every path of the project has.
fn short(folder: &str) -> String {
    let parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty() && !matches!(*p, "apps" | "packages" | "src" | "modules" | "modulos" | "features")).collect();
    if parts.is_empty() { folder.trim_end_matches('/').to_owned() } else { parts.join("/") }
}

/// How a file is named in a terminal that is in `cwd`.
fn reference(root: &Path, cwd: Option<&Path>, path: &str, lines: Option<(usize, usize)>) -> String {
    let whole = root.join(path);
    let name = cwd.and_then(|c| whole.strip_prefix(c).ok()).unwrap_or(&whole).to_string_lossy().into_owned();
    let name = match lines {
        Some((a, b)) if a == b => format!("{name}:{a}"),
        Some((a, b)) => format!("{name}:{a}-{b}"),
        None => name,
    };
    // Not even in quotes may it look like an option.
    let name = if name.starts_with('-') { format!("./{name}") } else { name };
    let plain = |c: char| c.is_alphanumeric() || "/._-:+@,\\".contains(c);
    if name.chars().all(plain) { name } else { format!("'{}'", name.replace('\'', r"'\''")) }
}

pub fn build(context: impl Fn() -> Context + 'static, write: impl Fn(String) + 'static) -> gtk::Box {
    let root = vertical(0);
    root.add_css_class("explorer");
    let page = Rc::new_cyclic(|weak| Page::new(weak, &root, Box::new(context), Box::new(write)));
    page.connect();
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Bubble);
    keys.connect_key_pressed({
        let page = Rc::downgrade(&page);
        move |_, key, _, state| {
            let Some(page) = page.upgrade() else { return glib::Propagation::Proceed };
            if key == gdk::Key::Escape { page.back() }
            else if key == gdk::Key::f && state.contains(gdk::ModifierType::CONTROL_MASK) { page.search.grab_focus(); }
            else { return glib::Propagation::Proceed }
            glib::Propagation::Stop
        }
    });
    root.add_controller(keys);
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    root.connect_map({
        let timer = timer.clone();
        move |_| {
            page.canvas.redraw();
            page.refresh();
            // The keys are for this page, not for the bar it was opened from.
            let view = page.canvas.view.clone();
            glib::idle_add_local_once(move || { view.grab_focus(); });
            let page = page.clone();
            let source = glib::timeout_add_local(REFRESH, move || { page.refresh(); glib::ControlFlow::Continue });
            if let Some(old) = timer.borrow_mut().replace(source) { old.remove() }
        }
    });
    root.connect_unmap(move |_| if let Some(source) = timer.borrow_mut().take() { source.remove() });
    root
}

impl Page {
    fn new(weak: &std::rc::Weak<Self>, root: &gtk::Box, context: Box<dyn Fn() -> Context>, write: Box<dyn Fn(String)>) -> Self {
        let heading = horizontal(12);
        heading.add_css_class("page-header");
        let folders = tool(Icon::Sidebar, &tr("Show or hide the folders"));
        let name = single_line("", "page-title");
        let features = gtk::DropDown::from_strings(&[]);
        features.set_valign(gtk::Align::Center);
        let gap = horizontal(0);
        gap.set_hexpand(true);
        let write_marked = button(t!("Write in the terminal"), "action");
        write_marked.set_valign(gtk::Align::Center);
        write_marked.set_visible(false);
        let search = gtk::SearchEntry::builder().placeholder_text(tr("Search names and code")).valign(gtk::Align::Center).build();
        let legend = horizontal(6);
        for (class, text) in [("edited", t!("Edited")), ("new", t!("New"))] {
            let dot = horizontal(0);
            dot.add_css_class("explorer-dot");
            dot.add_css_class(class);
            dot.set_valign(gtk::Align::Center);
            legend.append(&dot);
            legend.append(&single_line(&tr(text), "explorer-legend"));
        }
        let since = gtk::DropDown::from_strings(&[&tr("Changes since yesterday"), &tr("Changes of the last week"), &tr("Changes not committed")]);
        since.set_valign(gtk::Align::Center);
        for w in [folders.upcast_ref::<gtk::Widget>(), name.upcast_ref(), features.upcast_ref(), gap.upcast_ref(), write_marked.upcast_ref(), search.upcast_ref(), legend.upcast_ref(), since.upcast_ref()] {
            heading.append(w);
        }
        heading.append(&crate::console::window_buttons());
        let handle = gtk::WindowHandle::new();
        handle.set_child(Some(&heading));
        root.append(&handle);

        let tree = Tree::new({
            let page = weak.clone();
            move |click| if let Some(page) = page.upgrade() { page.from_tree(click) }
        });
        folders.connect_clicked({
            let tree = tree.root.downgrade();
            move |_| if let Some(tree) = tree.upgrade() { tree.set_visible(!tree.is_visible()) }
        });
        let canvas = Canvas::new({
            let page = weak.clone();
            move |hit, times| if let Some(page) = page.upgrade() { page.from_map(hit, times) }
        });
        let floor = gtk::Overlay::new();
        floor.set_child(Some(&canvas.view));
        floor.set_hexpand(true);
        let bar = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(10).row_spacing(6).max_children_per_line(2).halign(gtk::Align::Start).valign(gtk::Align::Start)
            .margin_top(10).margin_start(12).margin_end(12).build();
        let views = [button(t!("Features"), "explorer-view"), button(t!("Layers"), "explorer-view")];
        let view_bar = switch(true);
        for b in &views { view_bar.append(b) }
        let layer_bar = switch(false);
        let all_layers = button(t!("All of them"), "explorer-layer");
        layer_bar.append(&all_layers);
        let layers: Vec<gtk::Button> = (0..LAYERS).map(|l| gtk::Button::with_label(&layer_name(l))).collect();
        for b in &layers { layer_bar.append(b) }
        for b in [&view_bar, &layer_bar] {
            bar.append(b);
            if let Some(child) = b.parent() { child.set_focusable(false) }
        }
        floor.add_overlay(&bar);
        let zoom = horizontal(6);
        zoom.add_css_class("explorer-zoom");
        zoom.set_halign(gtk::Align::End);
        zoom.set_valign(gtk::Align::End);
        zoom.set_margin_end(12);
        zoom.set_margin_bottom(12);
        let whole = button(t!("Show all"), "explorer-whole");
        let (minus, plus) = (tool(Icon::Minus, &tr("Farther")), tool(Icon::Plus, &tr("Closer")));
        for (b, by) in [(&minus, 1.0 / 1.35), (&plus, 1.35)] {
            b.remove_css_class("explorer-tool");
            let canvas = Rc::downgrade(&canvas);
            b.connect_clicked(move |_| if let Some(c) = canvas.upgrade() { c.zoom(by) });
        }
        whole.connect_clicked({
            let canvas = Rc::downgrade(&canvas);
            move |_| if let Some(c) = canvas.upgrade() { c.whole() }
        });
        for b in [&minus, &plus, &whole] { zoom.append(b) }
        floor.add_overlay(&zoom);

        let side_list = vertical(0);
        let side = scroll(&side_list);
        side.add_css_class("explorer-side");
        side.set_hexpand(false);
        side.set_size_request(290, -1);
        side.set_visible(false);

        let reader = Reader::new({
            let page = weak.clone();
            move || if let Some(page) = page.upgrade() { page.show_reference() }
        });
        let reader_box = vertical(0);
        reader_box.add_css_class("explorer-reader");
        let reader_bar = vertical(8);
        reader_bar.add_css_class("explorer-reader-bar");
        let (first, second) = (horizontal(8), horizontal(8));
        let reader_path = single_line("", "explorer-path");
        reader_path.set_ellipsize(gtk::pango::EllipsizeMode::Start);
        reader_path.set_hexpand(true);
        let (code, changes) = (button(t!("Code"), "explorer-view"), gtk::Button::new());
        let which = switch(false);
        which.append(&code);
        which.append(&changes);
        let mark = gtk::Button::new();
        let send = button(t!("Write in the terminal"), "action");
        send.set_tooltip_text(Some(&tr("Choose lines to write only those")));
        let shut = tool(Icon::Close, &tr("Close"));
        first.append(&reader_path);
        first.append(&shut);
        for w in [which.upcast_ref::<gtk::Widget>(), send.upcast_ref(), mark.upcast_ref()] { second.append(w) }
        reader_bar.append(&first);
        reader_bar.append(&second);
        reader_box.append(&reader_bar);
        let reader_body = vertical(0);
        reader_box.append(&reader_body);
        reader_box.set_visible(false);
        let click = |b: &gtk::Button, act: fn(&Rc<Self>)| {
            let page = weak.clone();
            b.connect_clicked(move |_| if let Some(page) = page.upgrade() { act(&page) });
        };
        click(&code, |p| if let Some((f, _)) = p.reading.get() { p.read(f, false) });
        click(&changes, |p| if let Some((f, _)) = p.reading.get() { p.read(f, true) });
        click(&shut, |p| p.stop_reading());
        click(&send, |p| if let Some((f, _)) = p.reading.get() { p.write_file(f, p.reader.range()) });
        click(&mark, |p| if let Some((f, _)) = p.reading.get() { p.toggle_mark(f) });
        click(&write_marked, |p| p.write_marked());

        let split = gtk::Paned::builder().start_child(&floor).end_child(&reader_box).hexpand(true).shrink_start_child(false).shrink_end_child(false).build();
        let body = horizontal(0);
        body.add_css_class("explorer-body");
        for w in [tree.root.upcast_ref::<gtk::Widget>(), split.upcast_ref(), side.upcast_ref()] { body.append(w) }
        body.set_vexpand(true);
        let empty = reader::notice("");
        let stack = gtk::Stack::new();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&body, Some("map"));
        root.append(&stack);
        Self {
            name, features, search, since, legend, write_marked, stack, empty, tree, canvas, views, all_layers, layers, layer_bar, side, side_list, split, reader_box, reader, reader_body, reader_path, code, changes, mark,
            map: RefCell::default(),
            choice: RefCell::default(),
            listed: RefCell::default(),
            marked: RefCell::default(),
            reading: Cell::new(None),
            asked: Cell::new(0),
            seen: RefCell::default(),
            cwd: RefCell::default(),
            busy: Cell::new(false),
            quiet: Cell::new(false),
            context,
            write,
        }
    }

    fn connect(self: &Rc<Self>) {
        for (b, view) in self.views.iter().zip([View::Features, View::Layers]) {
            let page = Rc::downgrade(self);
            b.connect_clicked(move |_| if let Some(p) = page.upgrade() {
                p.change(true, |c| {
                    c.view = view;
                    // What was open in its place is not a place of the other view.
                    if view == View::Layers { (c.open, c.topic) = (None, None) } else if matches!(c.picked, Some(Picked::Box(_))) { c.picked = None }
                });
            });
        }
        let page = Rc::downgrade(self);
        self.all_layers.connect_clicked(move |_| if let Some(p) = page.upgrade() { p.change(false, |c| c.layers = 0) });
        for (layer, b) in self.layers.iter().enumerate() {
            let page = Rc::downgrade(self);
            b.connect_clicked(move |_| if let Some(p) = page.upgrade() { p.change(false, |c| c.toggle(layer as u8)) });
        }
        let page = Rc::downgrade(self);
        self.search.connect_search_changed(move |entry| if let Some(p) = page.upgrade() {
            let query = entry.text().trim().to_lowercase();
            if p.choice.borrow().query == query { return }
            p.change(true, |c| { if !query.is_empty() { c.close(); c.open = None } c.query = query });
        });
        let page = Rc::downgrade(self);
        self.search.connect_activate(move |_| if let Some(p) = page.upgrade() && let Some(first) = p.found().first() { p.go(*first) });
        let page = Rc::downgrade(self);
        self.search.connect_stop_search(move |_| if let Some(p) = page.upgrade() { p.back() });
        let page = Rc::downgrade(self);
        self.features.connect_selected_notify(move |list| if let Some(p) = page.upgrade() && !p.quiet.get() {
            let group = (list.selected() as usize).checked_sub(1).and_then(|i| p.listed.borrow().get(i).copied());
            p.change(true, |c| { c.close(); c.view = View::Features; c.open = group });
        });
        let page = Rc::downgrade(self);
        self.since.connect_selected_notify(move |_| if let Some(p) = page.upgrade() { p.refresh() });
    }

    /// Reads the project again only when it changed.
    fn refresh(self: &Rc<Self>) {
        if self.busy.replace(true) { return }
        let cwd = (self.context)().cwd;
        let since = self.since.selected() as usize;
        let day = |back: i32| glib::DateTime::now_local().and_then(|now| now.add_days(-back)).and_then(|d| glib::DateTime::from_local(d.year(), d.month(), d.day_of_month(), 0, 0, 0.0)).map_or(Since::Head, |d| Since::Moment(d.to_unix()));
        let from = match since { 0 => day(1), 1 => day(7), _ => Since::Head };
        let (page, before, asked) = (self.clone(), self.seen.borrow().clone(), cwd.clone());
        if before.is_none() && self.empty.text().is_empty() { self.empty.set_text(&tr("Reading the project…")) }
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || {
                let project = cwd.as_deref().and_then(project::detect)?;
                let known = before.filter(|b| b.project == project && b.since == since).map(|b| b.stamp);
                Some((map::read(&project, from, known, &|| false), project))
            }).await;
            page.busy.set(false);
            // Another terminal is in use by now, or another time was asked for.
            if (page.context)().cwd != asked || page.since.selected() as usize != since { return page.refresh() }
            *page.cwd.borrow_mut() = asked;
            match found {
                Ok(Some((Ok(None), _))) => {}
                Ok(Some((Ok(Some((map, stamp))), project))) => {
                    let new = page.seen.borrow().as_ref().is_none_or(|s| s.project != project);
                    *page.seen.borrow_mut() = Some(Seen { project, since, stamp });
                    page.take(Rc::new(map), new);
                }
                Ok(Some((Err(_), project))) => page.nothing(&if project.has_git { tr("Git could not read this project.") } else { tr("The explorer needs the project to use git.") }),
                _ => page.nothing(&tr("The terminal in use is not in a project folder.")),
            }
        });
    }

    fn nothing(self: &Rc<Self>, why: &str) {
        *self.seen.borrow_mut() = None;
        self.stop_reading();
        self.name.set_text(&tr("Explorer"));
        self.empty.set_text(why);
        self.dress_header(false);
        self.stack.set_visible_child_name("empty");
    }

    fn dress_header(&self, project: bool) {
        for w in [self.features.upcast_ref::<gtk::Widget>(), self.search.upcast_ref(), self.since.upcast_ref(), self.legend.upcast_ref()] { w.set_visible(project) }
        if !project { self.write_marked.set_visible(false) }
    }

    fn take(self: &Rc<Self>, map: Rc<Map>, new: bool) {
        let old = self.map.borrow().clone();
        let reading = self.reading.get().filter(|_| !new).and_then(|(file, changes)| Some((file, map.file(&old.files[file].path)?, changes)));
        // What it reads is not there any more, and its number would be of another file.
        if reading.is_none() { self.stop_reading() }
        self.map.replace(map.clone());
        self.reading.set(reading.map(|(_, now, changes)| (now, changes)));
        self.dress_header(true);
        self.name.set_text(&map.name);
        self.name.set_tooltip_text(map.limited.then(|| tr("The project is too big: some files are not here or were not read.")).as_deref());
        if new {
            self.search.set_text("");
            *self.choice.borrow_mut() = Choice::default();
            self.marked.borrow_mut().clear();
        } else {
            let kept = self.choice.borrow().carry(&old, &map);
            *self.choice.borrow_mut() = kept;
            self.marked.borrow_mut().retain(|p| map.file(p).is_some());
        }
        let mut listed: Vec<usize> = (0..map.groups.len()).filter(|g| map.groups[*g].kind == GroupKind::Feature).collect();
        listed.sort_by_key(|g| map.groups[*g].name.to_lowercase());
        let names: Vec<String> = std::iter::once(tr("Whole project")).chain(listed.iter().map(|g| group_name(&map, *g))).collect();
        self.quiet.set(true);
        self.features.set_model(Some(&gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>())));
        self.quiet.set(false);
        self.features.set_visible(!listed.is_empty());
        *self.listed.borrow_mut() = listed;
        // Without features there are no layers to look at.
        for w in [&self.views[0], &self.views[1]] { if let Some(bar) = w.parent() { bar.set_visible(map.layered()) } }
        self.show_layers(self.split.width());
        for (l, b) in self.layers.iter().enumerate() { b.set_visible(map.files.iter().any(|f| f.placed() && f.layer == Some(l as u8))) }
        self.tree.read(map.clone(), new);
        self.stack.set_visible_child_name("map");
        self.draw(new);
        // Somebody is reading it: it only moves if it is another text.
        if let Some((file, now, changes)) = reading
            && (map.files[now].text != old.files[file].text || map.files[now].change != old.files[file].change || (changes && map.base != old.base))
        {
            self.read(now, changes);
        }
    }

    fn change(self: &Rc<Self>, look: bool, with: impl FnOnce(&mut Choice)) {
        with(&mut self.choice.borrow_mut());
        self.draw(look);
    }

    /// Shows what is chosen everywhere; `look` moves the map to it.
    fn draw(self: &Rc<Self>, look: bool) {
        let (map, choice) = (self.map.borrow().clone(), self.choice.borrow().clone());
        let scene = Scene::new(&map, &choice, &|g| self.canvas.width(&group_name(&map, g)));
        for (b, view) in self.views.iter().zip([View::Features, View::Layers]) { on(b, choice.view == view) }
        on(&self.all_layers, choice.layers == 0);
        for (l, b) in self.layers.iter().enumerate() { on(b, choice.layers & (1 << l) != 0) }
        self.quiet.set(true);
        self.features.set_selected(self.listed.borrow().iter().position(|g| Some(*g) == choice.open).map_or(0, |i| i as u32 + 1));
        self.quiet.set(false);
        let found: BTreeSet<usize> = if choice.query.chars().count() > 1 { self.found().into_iter().collect() } else { BTreeSet::new() };
        let mut look_at = Look { marked: self.marked.borrow().clone(), ..Default::default() };
        if let Some(t) = &scene.trail {
            look_at.own = t.start.iter().copied().collect();
            look_at.related = t.files.iter().chain(&t.outside).copied().collect();
        } else if let Some(r) = &scene.relations {
            look_at.own = r.own.clone();
            look_at.related = r.uses.iter().chain(&r.used_by).copied().collect();
        } else {
            look_at.related = found.clone();
        }
        if let Some(Picked::Folder(path)) = &choice.picked { look_at.folder = Some(path.clone()) }
        if choice.layers != 0 { look_at.off = (0..map.files.len()).filter(|f| !choice.in_layers(map.files[*f].layer)).collect() }
        self.show_side(&map, &choice, &scene);
        let target = look.then(|| target(&scene));
        self.canvas.show(map, scene, choice.file, choice.layers, target);
        self.tree.show(look_at);
        self.show_marks();
    }

    // ---- what is chosen ----

    fn from_tree(self: &Rc<Self>, click: Click) {
        match click {
            Click::Folder(path) => {
                if self.choice.borrow().picked == Some(Picked::Folder(path.clone())) && self.tree.is_open(&path) {
                    self.tree.set_open(&path, false);
                    return self.change(true, |c| { c.close(); c.open = None });
                }
                self.tree.set_open(&path, true);
                self.go_folder(path);
            }
            Click::File(file) => self.go(file),
            Click::Read(file) => self.read(file, false),
        }
    }

    fn go_folder(self: &Rc<Self>, path: String) {
        self.stop_reading();
        let map = self.map.borrow().clone();
        let files = map.inside(&path);
        // A folder that is one layer of a feature is seen inside it.
        let first = files.clone().next().map(|f| &map.files[f]);
        let one = first.filter(|a| a.placed() && a.layer != Some(0) && files.clone().all(|f| { let b = &map.files[f]; b.placed() && (b.group, b.layer) == (a.group, a.layer) })).map(|f| f.group);
        self.change(true, |c| {
            c.close();
            c.open = one.filter(|_| c.view == View::Features);
            c.picked = Some(Picked::Folder(path));
        });
    }

    fn go(self: &Rc<Self>, file: usize) {
        let map = self.map.borrow().clone();
        let f = &map.files[file];
        self.change(true, |c| {
            c.close();
            c.file = Some(file);
            if c.view == View::Features {
                c.open = (f.placed() || c.open == Some(f.home)).then_some(f.home);
                c.topic = f.placed().then_some(file);
            }
        });
        if self.reading.get().is_some() { self.read(file, map.files[file].change.is_some()) }
    }

    fn from_map(self: &Rc<Self>, hit: Hit, times: i32) {
        let map = self.map.borrow().clone();
        let key = match hit {
            Hit::Nothing => return if self.choice.borrow().open.is_some() || times == 1 { self.change(false, Choice::close) },
            Hit::Close => return self.change(true, |c| { c.close(); c.open = None }),
            Hit::Key(key) => key,
        };
        match key {
            Key::File(file) => if times == 2 { self.read(file, false) } else if times == 1 { self.go(file) },
            Key::Node(_, group) if self.choice.borrow().view == View::Features => {
                // The rest of an open box is not a button.
                if self.choice.borrow().open == Some(group) { return self.change(false, Choice::close) }
                self.change(true, |c| { c.close(); c.open = Some(group) });
            }
            Key::Node(..) | Key::Slot(..) => self.change(false, |c| {
                let again = c.picked == Some(Picked::Box(key));
                c.close();
                if !again { c.picked = Some(Picked::Box(key)) }
            }),
            Key::Cell(_, _, first) => self.change(true, |c| {
                let again = c.file.is_none() && c.topic.is_some_and(|t| map.files[t].topic == map.files[first].topic);
                c.close();
                if !again { c.topic = Some(first) }
            }),
        }
    }

    /// One step back: what is read, what is chosen, what is open, what is looked for.
    fn back(self: &Rc<Self>) {
        if self.reading.get().is_some() { return self.stop_reading() }
        let c = self.choice.borrow().clone();
        if c.file.is_some() || c.topic.is_some() || c.picked.is_some() { self.change(true, Choice::close) }
        else if c.open.is_some() { self.change(true, |c| c.open = None) }
        else if !c.query.is_empty() { self.search.set_text("") }
        else { self.canvas.view.grab_focus(); }
    }

    /// The files with what is looked for: first by name.
    fn found(&self) -> Vec<usize> {
        let (map, choice) = (self.map.borrow(), self.choice.borrow());
        let mut out: Vec<usize> = (0..map.files.len()).filter(|f| map.files[*f].matches(&choice.query)).collect();
        out.sort_by_key(|f| !map.files[*f].name().to_lowercase().contains(&choice.query));
        out
    }

    // ---- the side ----

    /// A folder says how many times; a file, if it is marked.
    fn link(self: &Rc<Self>, text: &str, tip: &str, end: &str, ticked: bool, class: &str, act: impl Fn(&Rc<Self>) + 'static) {
        let inside = horizontal(8);
        let icon = icons::widget(if end.is_empty() { Icon::File } else { Icon::Folder }, 16);
        icon.add_css_class("explorer-icon");
        inside.append(&icon);
        let name = single_line(text, "");
        name.set_hexpand(true);
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        inside.append(&name);
        if !end.is_empty() { inside.append(&single_line(end, "explorer-count")) }
        if ticked { inside.append(&icons::widget(Icon::Check, 15)) }
        let b = gtk::Button::builder().child(&inside).tooltip_text(tip).build();
        b.add_css_class("explorer-link");
        if !class.is_empty() { b.add_css_class(class) }
        let page = Rc::downgrade(self);
        b.connect_clicked(move |_| if let Some(p) = page.upgrade() { act(&p) });
        self.side_list.append(&b);
    }

    fn section(&self, name: &str) {
        self.side_list.append(&label(name, "explorer-section"));
    }

    fn show_side(self: &Rc<Self>, map: &Rc<Map>, choice: &Choice, scene: &Scene) {
        clear(&self.side_list);
        self.side.vadjustment().set_value(0.0);
        let searching = choice.query.chars().count() > 1;
        let title = if let Some(file) = choice.file { map.files[file].name().to_owned() }
            else if let Some(topic) = choice.topic { Some(map.files[topic].topic.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| tr("General")) }
            else { match &choice.picked {
                Some(Picked::Folder(path)) => short(path),
                Some(Picked::Box(Key::Slot(layer, group))) => format!("{}, {}", group_name(map, *group), layer_name(*layer).to_lowercase()),
                Some(Picked::Box(Key::Node(_, group))) => group_name(map, *group),
                _ => match choice.open { Some(group) => group_name(map, group), None => String::new() },
            } };
        let any = !title.is_empty() || searching;
        self.side.set_visible(any && self.reading.get().is_none());
        if !any { return }
        let own_title = title.is_empty();
        let head = horizontal(6);
        let name = label(&if own_title { String::new() } else { title }, "explorer-title");
        name.set_hexpand(true);
        head.append(&name);
        if !own_title {
            let shut = tool(Icon::Close, &tr("Close"));
            shut.set_valign(gtk::Align::Start);
            let page = Rc::downgrade(self);
            shut.connect_clicked(move |_| if let Some(p) = page.upgrade() { p.change(true, |c| { c.close(); c.open = None }) });
            head.append(&shut);
        }
        self.side_list.append(&head);
        if let Some(file) = choice.file {
            let actions = vertical(6);
            actions.set_margin_top(8);
            let send = button(t!("Write in the terminal"), "action");
            let row = horizontal(6);
            row.set_homogeneous(true);
            let see = button(if map.files[file].change.is_some() { t!("See changes") } else { t!("See code") }, "explorer-see");
            let mark = button(if self.marked.borrow().contains(&map.files[file].path) { t!("Unmark") } else { t!("Mark") }, "explorer-mark");
            let page = Rc::downgrade(self);
            see.connect_clicked(move |_| if let Some(p) = page.upgrade() { let changed = p.map.borrow().files[file].change.is_some(); p.read(file, changed) });
            let page = Rc::downgrade(self);
            send.connect_clicked(move |_| if let Some(p) = page.upgrade() { p.write_file(file, None) });
            let page = Rc::downgrade(self);
            mark.connect_clicked(move |_| if let Some(p) = page.upgrade() { p.toggle_mark(file) });
            row.append(&see);
            row.append(&mark);
            actions.append(&row);
            actions.append(&send);
            self.side_list.append(&actions);
        }
        if let Some(trail) = &scene.trail {
            for layer in 0..LAYERS {
                let files: Vec<usize> = trail.files.iter().copied().filter(|f| map.files[*f].layer == Some(layer)).collect();
                if files.is_empty() { continue }
                self.section(&layer_name(layer));
                for f in files { self.file_link(map, f, if choice.file == Some(f) { "own" } else { "" }) }
            }
            if !trail.outside.is_empty() {
                self.section(&tr("In other features"));
                for f in trail.outside.iter().take(MOST_ROWS) { self.file_link(map, *f, "") }
            }
            let tables: BTreeSet<&String> = trail.files.iter().flat_map(|f| &map.files[*f].tables).collect();
            if !tables.is_empty() {
                self.section(&tr("Tables"));
                for t in tables { self.side_list.append(&single_line(t, "explorer-table")) }
            }
        } else if title_is_relation(choice) {
            let held;
            let r = match &scene.relations {
                Some(r) => r,
                None => {
                    let group = choice.open.expect("something is chosen");
                    let own = [Zone::Web, Zone::Server, Zone::Aside].into_iter().flat_map(|z| key_files(map, Key::Node(z, group))).collect();
                    held = map.relations(own);
                    &held
                }
            };
            for (name, files) in [(t!("Uses"), &r.uses), (t!("Used by"), &r.used_by)] {
                if files.is_empty() { continue }
                self.section(&tr(name));
                if choice.file.is_some() {
                    for f in files.iter().take(MOST_ROWS) { self.file_link(map, *f, "related") }
                    continue;
                }
                let mut folders: BTreeMap<&str, usize> = BTreeMap::new();
                for f in files { *folders.entry(map.files[*f].path.rsplit_once('/').map_or("", |(d, _)| d)).or_default() += 1 }
                let mut folders: Vec<_> = folders.into_iter().collect();
                folders.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
                for (folder, count) in folders.into_iter().take(MOST_ROWS) {
                    let path = format!("{folder}/");
                    let name = if folder.is_empty() { tr("Root") } else { short(folder) };
                    self.link(&name, folder, &count.to_string(), false, "related", move |p| if path != "/" { p.go_folder(path.clone()) });
                }
            }
            if r.uses.is_empty() && r.used_by.is_empty() { self.side_list.append(&label(&tr("No connections with the rest were found."), "hint")) }
        } else if searching {
            let found = self.found();
            name.set_text(&files_count(found.len()));
            for f in found.iter().take(MOST_ROWS) { self.file_link(map, *f, "") }
        }
    }

    fn file_link(self: &Rc<Self>, map: &Rc<Map>, file: usize, class: &str) {
        let ticked = self.marked.borrow().contains(&map.files[file].path);
        self.link(map.files[file].name(), &map.files[file].path, "", ticked, class, move |p| p.go(file));
    }

    // ---- reading and writing ----

    fn read(self: &Rc<Self>, file: usize, changes: bool) {
        let map = self.map.borrow().clone();
        let f = &map.files[file];
        let first = self.reading.get().is_none();
        let changes = changes && f.change.is_some();
        self.reading.set(Some((file, changes)));
        let asked = self.asked.get() + 1;
        self.asked.set(asked);
        self.reader.clear();
        if self.choice.borrow().file != Some(file) { self.go_quiet(file) }
        // The text takes the room of the side too.
        let room = self.split.width() + if self.side.is_visible() { self.side.width() } else { 0 };
        self.side.set_visible(false);
        self.reader_box.set_visible(true);
        if first { self.split.set_position((f64::from(room) * 0.46) as i32) }
        self.show_layers(room);
        self.reader_path.set_text(&f.path);
        self.reader_path.set_tooltip_text(Some(&f.path));
        on(&self.code, !changes);
        on(&self.changes, changes);
        self.changes.set_visible(f.change.is_some());
        self.changes.set_label(&match f.change {
            Some(c) if c.new && c.added == 0 => tr("New"),
            Some(c) => trf("Changes +{added} −{removed}", &[("added", &c.added.to_string()), ("removed", &c.removed.to_string())]),
            None => String::new(),
        });
        self.show_marks();
        let query = self.choice.borrow().query.clone();
        let Some(text) = f.text.clone() else { return self.fill_reader(Err(t!("This file cannot be shown here: it is not text, it is too long or it holds keys."))) };
        if !changes { return self.fill_reader(Ok((Text::Whole(&text), &query))) }
        let (Some(base), Some(seen)) = (map.base.clone(), self.seen.borrow().clone()) else { return self.fill_reader(Ok((Text::New(&text), &query))) };
        let (page, path, whole) = (self.clone(), f.path.clone(), text.clone());
        glib::spawn_future_local(async move {
            let diff = gio::spawn_blocking(move || map::difference(&seen.project, &base, &path, &whole)).await;
            // Something else is read by now.
            if page.reading.get().is_none() || page.asked.get() != asked { return }
            match diff {
                Ok(Ok(diff)) if !diff.is_empty() => page.fill_reader(Ok((Text::Changes(&diff), &query))),
                // Git does not know it yet.
                Ok(Ok(_)) => page.fill_reader(Ok((Text::New(&text), &query))),
                _ => page.fill_reader(Err(t!("The changes of this file could not be read."))),
            }
        });
    }

    fn go_quiet(self: &Rc<Self>, file: usize) {
        let reading = self.reading.take();
        self.go(file);
        self.reading.set(reading);
    }

    fn fill_reader(&self, what: Result<(Text, &str), &str>) {
        clear(&self.reader_body);
        match what {
            Ok((text, query)) => {
                self.reader_body.append(&self.reader.root);
                self.reader.show(text, query);
            }
            Err(why) => self.reader_body.append(&reader::notice(why)),
        }
    }

    fn stop_reading(self: &Rc<Self>) {
        if self.reading.take().is_none() { return }
        self.reader_box.set_visible(false);
        self.show_layers(0);
        self.draw(false);
    }

    /// Next to the text there may be no room for them.
    fn show_layers(&self, room: i32) {
        self.layer_bar.set_visible(self.map.borrow().layered() && (self.reading.get().is_none() || room > 1300));
    }

    /// The path in the reader says which lines will be written.
    fn show_reference(&self) {
        let Some((file, _)) = self.reading.get() else { return };
        let map = self.map.borrow();
        let Some(f) = map.files.get(file) else { return };
        self.reader_path.set_text(&match self.reader.range() {
            Some((a, b)) if a == b => format!("{}:{a}", f.path),
            Some((a, b)) => format!("{}:{a}-{b}", f.path),
            None => f.path.clone(),
        });
    }

    fn show_marks(&self) {
        let marked = self.marked.borrow();
        self.write_marked.set_visible(!marked.is_empty());
        self.write_marked.set_label(&if marked.len() == 1 { tr("Write 1 marked in the terminal") } else { trf("Write {count} marked in the terminal", &[("count", &marked.len().to_string())]) });
        if let Some((file, _)) = self.reading.get() {
            self.mark.set_label(&tr(if marked.contains(&self.map.borrow().files[file].path) { t!("Unmark") } else { t!("Mark") }));
        }
    }

    fn toggle_mark(self: &Rc<Self>, file: usize) {
        let path = self.map.borrow().files[file].path.clone();
        let mut marked = self.marked.borrow_mut();
        if !marked.remove(&path) { marked.insert(path); }
        drop(marked);
        self.draw(false);
    }

    fn write_file(self: &Rc<Self>, file: usize, lines: Option<(usize, usize)>) {
        let path = self.map.borrow().files[file].path.clone();
        self.write_paths(&[(path, lines)]);
    }

    fn write_marked(self: &Rc<Self>) {
        let marked: Vec<_> = self.marked.take().into_iter().map(|p| (p, None)).collect();
        self.draw(false);
        self.write_paths(&marked);
    }

    /// The terminal in use may be another one since the page was read: these are not its files.
    fn write_paths(self: &Rc<Self>, paths: &[(String, Option<(usize, usize)>)]) {
        if (self.context)().cwd != *self.cwd.borrow() { return self.refresh() }
        let Some(root) = self.seen.borrow().as_ref().map(|s| s.project.root.clone()) else { return };
        let cwd = self.cwd.borrow().clone();
        let text: String = paths.iter().map(|(p, lines)| reference(&root, cwd.as_deref(), p, *lines) + " ").collect();
        (self.write)(text);
    }
}

fn title_is_relation(choice: &Choice) -> bool {
    choice.file.is_some() || choice.picked.is_some() || choice.open.is_some()
}

/// What to look at: the path of a file, what is open, or all of it.
fn target(scene: &Scene) -> Rect {
    let open: Vec<Rect> = scene.items.iter().filter(|i| matches!(i.kind, Kind::Open(_))).map(|i| i.rect).collect();
    let lit: Vec<Rect> = if scene.trail.is_some() && !open.is_empty() { scene.items.iter().filter(|i| i.mark == Mark::Lit && !matches!(i.kind, Kind::Node)).map(|i| i.rect).collect() } else { Vec::new() };
    let all = [Rect { x: 0.0, y: 0.0, w: scene.w, h: scene.h }];
    let seen = if !lit.is_empty() { &lit[..] } else if !open.is_empty() { &open[..] } else { &all[..] };
    let edge = |f: fn(&Rect) -> f64, pick: fn(f64, f64) -> f64, start: f64| seen.iter().map(f).fold(start, pick);
    let (x, y) = (edge(|r| r.x, f64::min, f64::INFINITY), edge(|r| r.y, f64::min, f64::INFINITY));
    let (right, low) = (edge(|r| r.x + r.w, f64::max, f64::NEG_INFINITY), edge(|r| r.y + r.h, f64::max, f64::NEG_INFINITY));
    // The names of the layers are over the first row of cells.
    let over = if lit.is_empty() { 0.0 } else { 62.0 };
    Rect { x, y: y - over, w: right - x, h: low - y + over }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_named_as_its_terminal_sees_it_and_cannot_run_anything() {
        let root = Path::new("/p/app");
        let named = |cwd: &str, path: &str, lines| reference(root, Some(Path::new(cwd)), path, lines);
        assert_eq!(named("/p/app", "src/a.ts", None), "src/a.ts");
        assert_eq!(named("/p/app", "src/a.ts", Some((12, 20))), "src/a.ts:12-20");
        assert_eq!(named("/p/app", "src/a.ts", Some((12, 12))), "src/a.ts:12");
        assert_eq!(named("/p/app/src", "src/a.ts", None), "a.ts");
        assert_eq!(named("/p/app/docs", "src/a.ts", None), "/p/app/src/a.ts");
        assert_eq!(named("/p/app", "a b/$(x)'.ts", None), r"'a b/$(x)'\''.ts'");
        assert_eq!(named("/p/app", "-rf", None), "./-rf");
    }

    #[test]
    fn a_path_loses_the_folders_that_all_have() {
        assert_eq!(short("apps/api/src/modules/ventas/http/"), "api/ventas/http");
        assert_eq!(short("src/"), "src");
    }
}
