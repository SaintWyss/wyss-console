//! The folders next to the map, with the same thing chosen.
use crate::icons::{self, Icon};
use crate::personalization::{clear, horizontal, single_line, vertical};
use crate::view::TermView;
use gtk::{gdk, glib, graphene, prelude::*};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use wyss_console::project::map::Map;
use wyss_console::project::map::tree::{Folder, Row};

const STEP: i32 = 14;

pub enum Click {
    /// The name of a folder.
    Folder(String),
    File(usize),
    /// Twice on a file.
    Read(usize),
}

/// What is chosen, seen from the folders.
#[derive(Default)]
pub struct Look {
    pub folder: Option<String>,
    pub own: BTreeSet<usize>,
    pub related: BTreeSet<usize>,
    /// The ones out of the chosen layers or of what is looked for.
    pub off: BTreeSet<usize>,
    pub marked: BTreeSet<String>,
}

struct Line {
    row: Row,
    line: gtk::Box,
    button: gtk::Button,
    check: Option<TermView>,
}

pub struct Tree {
    pub root: gtk::ScrolledWindow,
    list: gtk::Box,
    map: RefCell<Rc<Map>>,
    folders: RefCell<Folder>,
    open: RefCell<BTreeSet<String>>,
    lines: RefCell<Vec<Line>>,
    look: RefCell<Look>,
    /// What was last brought into view.
    seen: RefCell<String>,
    click: Box<dyn Fn(Click)>,
}

impl Tree {
    pub fn new(click: impl Fn(Click) + 'static) -> Rc<Self> {
        let list = vertical(0);
        let root = crate::personalization::scroll(&list);
        root.add_css_class("explorer-tree");
        root.set_size_request(290, -1);
        root.set_hexpand(false);
        Rc::new(Self {
            root, list,
            map: RefCell::default(),
            folders: RefCell::default(),
            open: RefCell::default(),
            lines: RefCell::default(),
            look: RefCell::default(),
            seen: RefCell::default(),
            click: Box::new(click),
        })
    }

    /// Another reading of the project; `new` when it is another project.
    pub fn read(self: &Rc<Self>, map: Rc<Map>, new: bool) {
        let folders = Folder::new(&map);
        if new {
            let mut open = self.open.borrow_mut();
            open.clear();
            // The one with the most files is where the program is.
            open.extend(folders.folders.iter().max_by_key(|f| map.inside(&f.path).len()).map(|f| f.path.clone()));
            self.seen.borrow_mut().clear();
        }
        *self.folders.borrow_mut() = folders;
        *self.map.borrow_mut() = map;
        self.lines.borrow_mut().clear();
        self.fill();
    }

    pub fn is_open(&self, path: &str) -> bool {
        self.open.borrow().contains(path)
    }

    pub fn set_open(self: &Rc<Self>, path: &str, open: bool) {
        if open { self.open.borrow_mut().insert(path.to_owned()); } else { self.open.borrow_mut().remove(path); }
        self.fill();
    }

    pub fn show(self: &Rc<Self>, look: Look) {
        // What is chosen has to be seen: its folders are opened, once.
        let at = look.folder.clone().or_else(|| (look.own.len() == 1).then(|| self.map.borrow().files[*look.own.first().expect("one")].path.clone())).unwrap_or_default();
        *self.look.borrow_mut() = look;
        let new = *self.seen.borrow() != at;
        if new {
            let folder = at.strip_suffix('/').unwrap_or(&at);
            self.open.borrow_mut().extend(folder.match_indices('/').map(|(i, _)| folder[..=i].to_owned()));
            *self.seen.borrow_mut() = at.clone();
        }
        self.fill();
        if new && !at.is_empty() {
            let me = self.clone();
            // After the new rows have their place.
            glib::idle_add_local_once(move || me.bring(&at));
        }
    }

    fn path(&self, row: &Row) -> String {
        match row { Row::Folder { path, .. } => path.clone(), Row::File { file, .. } => self.map.borrow().files[*file].path.clone() }
    }

    fn bring(&self, path: &str) {
        let lines = self.lines.borrow();
        let Some(line) = lines.iter().find(|l| self.path(&l.row) == path) else { return };
        let (Some(r), bar) = (line.line.compute_bounds(&self.list), self.root.vadjustment()) else { return };
        let (top, h) = (f64::from(r.y()), f64::from(r.height()));
        if top < bar.value() || top + h > bar.value() + bar.page_size() { bar.set_value(top - bar.page_size() / 3.0) }
    }

    /// Puts the rows, or only dresses them again when they are the same.
    // ponytail: a widget per row. A folder of thousands of files opens slowly; a ListView if it hurts.
    fn fill(self: &Rc<Self>) {
        let rows = self.folders.borrow().rows(&|p| self.open.borrow().contains(p));
        if !self.lines.borrow().iter().map(|l| &l.row).eq(rows.iter()) {
            let (y, held) = (self.root.vadjustment().value(), self.lines.borrow().iter().find(|l| l.button.has_focus()).map(|l| self.path(&l.row)));
            clear(&self.list);
            let map = self.map.borrow().clone();
            let lines: Vec<Line> = rows.into_iter().map(|row| self.line(&map, row)).collect();
            for l in &lines { self.list.append(&l.line) }
            if let Some(l) = held.and_then(|h| lines.iter().find(|l| self.path(&l.row) == h)) { l.button.grab_focus(); }
            *self.lines.borrow_mut() = lines;
            let bar = self.root.vadjustment();
            glib::idle_add_local_once(move || bar.set_value(y));
        }
        self.dress();
    }

    fn line(self: &Rc<Self>, map: &Rc<Map>, row: Row) -> Line {
        let line = horizontal(0);
        line.add_css_class("explorer-row");
        let depth = match &row { Row::Folder { depth, .. } | Row::File { depth, .. } => *depth as i32 };
        // A thin line for each folder it is in.
        let guides = TermView::plain(move |me, snap, _, h| {
            let color = me.color();
            for i in 0..depth { snap.append_color(&color, &graphene::Rect::new((i * STEP + 15) as f32, 0.0, 1.0, h)) }
        });
        guides.add_css_class("explorer-guides");
        guides.set_size_request(8 + depth * STEP, -1);
        line.append(&guides);
        let button = gtk::Button::new();
        button.add_css_class("explorer-name");
        button.set_hexpand(true);
        let inside = horizontal(6);
        let mut check = None;
        let changes = |files: &mut dyn Iterator<Item = usize>| {
            let mut out: Option<bool> = None;
            for c in files.filter_map(|f| map.files[f].change) { out = Some(out.unwrap_or(true) && c.new) }
            out
        };
        let (icon, name, changed, count) = match &row {
            Row::Folder { path, name, .. } => {
                let open = self.open.borrow().contains(path);
                let fold = gtk::Button::builder().child(&icons::widget(Icon::Chevron, 14)).focusable(false).valign(gtk::Align::Center).build();
                fold.add_css_class("explorer-fold");
                if open { fold.add_css_class("open") }
                let (me, path2) = (Rc::downgrade(self), path.clone());
                fold.connect_clicked(move |_| if let Some(me) = me.upgrade() { let open = me.is_open(&path2); me.set_open(&path2, !open) });
                line.append(&fold);
                button.add_css_class("folder");
                let (me, path2) = (Rc::downgrade(self), path.clone());
                button.connect_clicked(move |_| if let Some(me) = me.upgrade() { (me.click)(Click::Folder(path2.clone())) });
                let range = map.inside(path);
                (if open { Icon::FolderOpen } else { Icon::Folder }, name.clone(), changes(&mut range.clone()), Some(range.len()))
            }
            Row::File { file, .. } => {
                let file = *file;
                let gap = horizontal(0);
                gap.set_size_request(20, -1);
                line.append(&gap);
                let me = Rc::downgrade(self);
                button.connect_clicked(move |_| if let Some(me) = me.upgrade() { (me.click)(Click::File(file)) });
                let twice = gtk::GestureClick::new();
                twice.set_propagation_phase(gtk::PropagationPhase::Capture);
                let me = Rc::downgrade(self);
                twice.connect_pressed(move |_, times, _, _| if times == 2 && let Some(me) = me.upgrade() { (me.click)(Click::Read(file)) });
                button.add_controller(twice);
                button.set_tooltip_text(Some(&map.files[file].path));
                (Icon::File, map.files[file].name().to_owned(), changes(&mut std::iter::once(file)), None)
            }
        };
        let icon = icons::widget(icon, 17);
        icon.add_css_class("explorer-icon");
        inside.append(&icon);
        let text = single_line(&name, "explorer-label");
        inside.append(&text);
        if let Some(new) = changed {
            let dot = horizontal(0);
            dot.add_css_class("explorer-dot");
            if new { dot.add_css_class("new") }
            dot.set_valign(gtk::Align::Center);
            inside.append(&dot);
        }
        let end = horizontal(0);
        end.set_hexpand(true);
        inside.append(&end);
        if let Some(count) = count {
            inside.append(&single_line(&count.to_string(), "explorer-count"));
        } else {
            let tick = icons::widget(Icon::Check, 15);
            tick.add_css_class("explorer-check");
            tick.set_visible(false);
            inside.append(&tick);
            check = Some(tick);
        }
        button.set_child(Some(&inside));
        let keys = gtk::EventControllerKey::new();
        let (me, path) = (Rc::downgrade(self), self.path(&row));
        keys.connect_key_pressed(move |_, key, _, _| {
            let (Some(me), true) = (me.upgrade(), path.ends_with('/')) else { return glib::Propagation::Proceed };
            match key {
                gdk::Key::Right if !me.is_open(&path) => me.set_open(&path, true),
                gdk::Key::Left if me.is_open(&path) => me.set_open(&path, false),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        button.add_controller(keys);
        line.append(&button);
        Line { row, line, button, check }
    }

    fn dress(&self) {
        let (map, look) = (self.map.borrow(), self.look.borrow());
        for l in self.lines.borrow().iter() {
            let (own, related, off) = match &l.row {
                Row::File { file, .. } => {
                    if let Some(check) = &l.check { check.set_visible(look.marked.contains(&map.files[*file].path)) }
                    (look.folder.is_none() && look.own.contains(file), look.related.contains(file), look.off.contains(file))
                }
                Row::Folder { path, .. } => {
                    let (range, closed) = (map.inside(path), !self.open.borrow().contains(path));
                    let any = |set: &BTreeSet<usize>| set.range(range.clone()).next().is_some();
                    let own = look.folder.as_deref() == Some(path) || closed && look.folder.is_none() && any(&look.own);
                    // An open folder shows it in its own rows.
                    (own, closed && any(&look.related), look.off.range(range.clone()).count() == range.len())
                }
            };
            for (class, on) in [("own", own), ("related", related && !own), ("off", off && !own)] {
                if on { l.line.add_css_class(class) } else { l.line.remove_css_class(class) }
            }
        }
    }
}
