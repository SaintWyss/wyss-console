//! The technical report of the project of the terminal in use: what `wyss-panel report` kept.
mod diagram;
pub mod graph;
mod pdf;

use crate::i18n::{tr, trf};
use crate::personalization::{clear, horizontal, label, scroll, single_line, vertical};
use crate::t;
use gtk::{gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use wyss_console::project::report::{self, Api, Block, Chapter, Cite, Colors, Operation, Table, Text};
use wyss_console::project::{self, Project};

pub const CSS: &str = include_str!("report.css");
const REQUEST: &str = t!(
    "Write the technical report of this project in English: run wyss-panel report guide and follow what it says"
);
const REQUEST_SOME: &str = t!(
    "Update these chapters of the technical report of this project in English: {names}. Run wyss-panel report guide and follow what it says"
);
const REFRESH: Duration = Duration::from_secs(1);

type Entry = (&'static str, &'static str, &'static str);
const GROUPS: [(&str, &[Entry]); 4] = [
    (t!("System"), &[
        ("overview", t!("Overview"), t!("Scope, limits and goals")),
        ("architecture", t!("Architecture"), t!("Components and how they communicate")),
        ("decisions", t!("Decisions"), t!("What was chosen and why")),
    ]),
    (t!("UML models"), &[
        ("classes", t!("Classes"), t!("Central types and modules")),
        ("sequences", t!("Sequences"), t!("Main flows")),
        ("states", t!("States"), t!("Life cycle")),
    ]),
    (t!("Interfaces and data"), &[
        ("api", t!("API"), t!("Operations and protocol")),
        ("data", t!("Data"), t!("Tables, keys and relations")),
        ("design", t!("Interface design"), t!("Parts and colors")),
    ]),
    (t!("Quality"), &[
        ("security", t!("Security"), t!("Boundaries and controls")),
        ("risks", t!("Risks and debt"), t!("Problems and proposals")),
    ]),
];

/// The terminal in use, seen from here.
#[derive(Clone, Default)]
pub struct Context {
    pub cwd: Option<PathBuf>,
    pub agent: bool,
}

#[derive(Clone, Default, PartialEq)]
struct Seen {
    project: Option<Project>,
    stamp: Option<SystemTime>,
    marks: Vec<Option<(SystemTime, u64)>>,
}

/// What tells that a chapter needs a review, next to its name.
struct Review {
    files: gtk::Label,
    update: gtk::Button,
}

struct Page {
    name: gtk::Label,
    commit: gtk::Label,
    written: gtk::Label,
    update: gtk::Button,
    export: gtk::Button,
    /// How the last export went.
    note: gtk::Label,
    hint: gtk::Label,
    body: gtk::Box,
    rows: RefCell<Vec<(&'static str, gtk::Button, gtk::Label)>>,
    review: RefCell<Option<Review>>,
    main: RefCell<Option<gtk::Box>>,
    chapters: RefCell<Arc<Vec<Chapter>>>,
    /// The quoted files that changed, for each chapter.
    changed: RefCell<Vec<Vec<String>>>,
    seen: RefCell<Option<Seen>>,
    /// The folder of the terminal the page was read for.
    cwd: RefCell<Option<PathBuf>>,
    reading: Cell<bool>,
    agent: Cell<Option<bool>>,
    chosen: RefCell<String>,
    context: Box<dyn Fn() -> Context>,
    ask: Rc<dyn Fn(String)>,
}

pub fn build(context: impl Fn() -> Context + 'static, ask: impl Fn(String) + 'static) -> gtk::Box {
    let root = vertical(0);
    // Same list, rows and tables as Arsenal.
    root.add_css_class("arsenal");
    root.add_css_class("report");
    let heading = horizontal(16);
    heading.add_css_class("page-header");
    let name = single_line("", "page-title");
    let commit = single_line("", "report-commit");
    commit.set_hexpand(true);
    let (written, hint) = (single_line("", "hint"), single_line("", "hint"));
    let update = crate::personalization::button(t!("Update report"), "action");
    update.set_valign(gtk::Align::Center);
    let export = crate::personalization::button(t!("Export PDF"), "action");
    export.set_valign(gtk::Align::Center);
    let note = single_line("", "hint");
    note.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    for w in [name.upcast_ref::<gtk::Widget>(), commit.upcast_ref(), note.upcast_ref(), written.upcast_ref(), hint.upcast_ref(), export.upcast_ref(), update.upcast_ref()] {
        heading.append(w);
    }
    heading.append(&crate::console::window_buttons());
    let handle = gtk::WindowHandle::new();
    handle.set_child(Some(&heading));
    root.append(&handle);
    let body = horizontal(0);
    body.set_vexpand(true);
    root.append(&body);

    let ask: Rc<dyn Fn(String)> = Rc::new(ask);
    let page = Rc::new(Page {
        name, commit, written, update, export, note, hint, body, ask,
        rows: RefCell::default(),
        main: RefCell::default(),
        review: RefCell::default(),
        changed: RefCell::default(),
        chapters: RefCell::default(),
        seen: RefCell::default(),
        cwd: RefCell::default(),
        reading: Cell::new(false),
        agent: Cell::new(None),
        chosen: RefCell::new("overview".into()),
        context: Box::new(context),
    });
    page.update.connect_clicked({
        let page = Rc::downgrade(&page);
        move |_| if let Some(page) = page.upgrade() { page.ask_update() }
    });
    page.export.connect_clicked({
        let page = Rc::downgrade(&page);
        move |_| if let Some(page) = page.upgrade() { page.export() }
    });
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    root.connect_map({
        let timer = timer.clone();
        move |_| {
            // Opening the page compares the files themselves: their dates can be kept by a copy.
            if let Some(seen) = page.seen.borrow_mut().as_mut() { seen.marks.clear(); }
            page.refresh();
            let page = page.clone();
            let source = glib::timeout_add_local(REFRESH, move || {
                page.refresh();
                glib::ControlFlow::Continue
            });
            if let Some(old) = timer.borrow_mut().replace(source) {
                old.remove();
            }
        }
    });
    root.connect_unmap(move |_| {
        if let Some(source) = timer.borrow_mut().take() {
            source.remove();
        }
    });
    root
}

impl Page {
    /// Looks for the project and reads its report again only when it changed.
    fn refresh(self: &Rc<Self>) {
        let context = (self.context)();
        if self.agent.replace(Some(context.agent)) != Some(context.agent) {
            self.show_actions();
        }
        if self.reading.replace(true) {
            return;
        }
        let (page, before, held) = (self.clone(), self.seen.borrow().clone(), self.chapters.borrow().clone());
        let cwd = context.cwd.clone();
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || {
                let project = context.cwd.as_deref().and_then(project::detect);
                let dir = project.as_ref().and_then(report::path);
                let stamp = dir.as_deref().and_then(report::stamp);
                let same = before.as_ref().is_some_and(|b| b.project == project && b.stamp == stamp);
                let chapters = if same { held } else {
                    Arc::new(project.as_ref().zip(dir).map(|(p, dir)| report::chapters(p, &dir)).unwrap_or_default())
                };
                let marks = project.as_ref().map(|p| report::marks(p, &chapters)).unwrap_or_default();
                if same && before.is_some_and(|b| b.marks == marks) {
                    return None;
                }
                let changed = project.as_ref().map(|p| report::changed(p, &chapters)).unwrap_or_default();
                Some((Seen { project, stamp, marks }, chapters, changed, same))
            }).await;
            page.reading.set(false);
            // Another terminal is in use by now: this is not its project.
            if (page.context)().cwd != cwd {
                return;
            }
            *page.cwd.borrow_mut() = cwd;
            if let Ok(Some((seen, chapters, changed, same))) = found {
                *page.seen.borrow_mut() = Some(seen);
                let before = page.chapters.replace(chapters);
                *page.changed.borrow_mut() = changed;
                // Work on the project moves the marks, not what is being read.
                if same { page.show_actions() } else { page.show(&before) }
            }
        });
    }

    fn show_actions(self: &Rc<Self>) {
        let (written, agent) = (!self.chapters.borrow().is_empty(), self.agent.get() == Some(true));
        self.update.set_visible(written && agent);
        self.update.set_label(&tr(if self.to_review().is_empty() { t!("Update report") } else { t!("Update what changed") }));
        self.export.set_visible(written);
        self.show_marks();
        self.hint.set_visible(written && !agent);
        self.hint.set_label(&tr("Open an agent in this folder to update it"));
        if !written && self.seen.borrow().is_some() {
            self.show_empty();
        }
    }

    /// The chapters that quote something that changed.
    fn to_review(&self) -> Vec<String> {
        let (chapters, changed) = (self.chapters.borrow(), self.changed.borrow());
        chapters.iter().zip(changed.iter()).filter(|(_, files)| !files.is_empty()).map(|(c, _)| c.name.clone()).collect()
    }

    fn show_marks(&self) {
        let review = self.to_review();
        for (key, _, mark) in self.rows.borrow().iter() {
            mark.set_visible(review.iter().any(|name| name == key));
        }
        if let Some(shown) = self.review.borrow().as_ref() {
            let (chapters, changed, chosen) = (self.chapters.borrow(), self.changed.borrow(), self.chosen.borrow());
            let files = chapters.iter().zip(changed.iter()).find(|(c, _)| c.name == *chosen).map(|(_, f)| f.as_slice()).unwrap_or_default();
            shown.files.set_visible(!files.is_empty());
            shown.files.set_label(&changed_files(files.len()));
            shown.files.set_tooltip_text(Some(&files.join("\n")));
            shown.update.set_visible(!files.is_empty() && self.agent.get() == Some(true));
        }
    }

    /// The terminal in use may be another one since the page was read: what is on the page is not
    /// for its agent.
    fn request(self: &Rc<Self>, text: String) {
        if (self.context)().cwd == *self.cwd.borrow() { (self.ask)(text) } else { self.refresh() }
    }

    /// Asks only for what needs a review; for everything when nothing does.
    fn ask_update(self: &Rc<Self>) {
        let review = self.to_review();
        self.request(if review.is_empty() { tr(REQUEST) } else { request_some(&review) });
    }

    fn export(self: &Rc<Self>) {
        let window = self.export.root().and_downcast::<gtk::Window>();
        let name = self.name.label();
        let dialog = gtk::FileDialog::builder()
            .title(tr("Export PDF"))
            .modal(true)
            .initial_name(trf("report-{name}.pdf", &[("name", &name)]))
            .build();
        // What is on the page now: it may change while the dialog is open, and while GTK prints.
        let subtitle = [self.commit.label(), self.written.label()].iter().filter(|t| !t.is_empty()).map(|t| t.as_str()).collect::<Vec<_>>().join("   ");
        let (chapters, changed) = (self.chapters.borrow().clone(), self.changed.borrow().clone());
        let page = self.clone();
        dialog.save(window.clone().as_ref(), gio::Cancellable::NONE, move |result| {
            let path = match result.map(|file| file.path()) {
                Ok(Some(path)) => path,
                Err(error) if error.matches(gtk::DialogError::Dismissed) || error.matches(gtk::DialogError::Cancelled) => return,
                other => {
                    let error = other.err().map(|e| e.message().to_string()).unwrap_or_else(|| tr("choose a folder of this computer"));
                    page.note.set_label(&trf("Could not save the PDF: {error}", &[("error", &error)]));
                    return;
                }
            };
            let done = pdf::export(&page.body, window.as_ref(), &name, &subtitle, &chapters, &changed, &path);
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            page.note.set_label(&match done {
                Ok(()) => trf("Saved as {file}", &[("file", &file)]),
                Err(error) => trf("Could not save the PDF: {error}", &[("error", &error)]),
            });
            page.note.set_tooltip_text(Some(&path.to_string_lossy()));
        });
    }

    fn show_empty(self: &Rc<Self>) {
        clear(&self.body);
        self.rows.borrow_mut().clear();
        *self.main.borrow_mut() = None;
        *self.review.borrow_mut() = None;
        let project = self.seen.borrow().as_ref().is_some_and(|s| s.project.is_some());
        let empty = vertical(14);
        empty.set_hexpand(true);
        empty.set_halign(gtk::Align::Center);
        empty.set_valign(gtk::Align::Center);
        let say = |text: &str, class: &str| {
            let line = label(&tr(text), class);
            line.set_max_width_chars(60);
            line.set_justify(gtk::Justification::Center);
            line.set_xalign(0.5);
            empty.append(&line);
        };
        if !project {
            say(t!("The terminal in use is not in a project folder."), "detail-empty");
        } else {
            say(t!("This project has no report yet."), "report-heading");
            say(t!("The agent reads the project and writes it. It takes a few minutes and uses your plan: about 150 to 250 thousand tokens."), "hint");
            if self.agent.get() == Some(true) {
                let button = crate::personalization::button(t!("Generate report"), "action");
                button.set_halign(gtk::Align::Center);
                let page = Rc::downgrade(self);
                button.connect_clicked(move |_| if let Some(page) = page.upgrade() { page.request(tr(REQUEST)) });
                empty.append(&button);
            } else {
                say(t!("Open an agent in this folder to generate it"), "hint");
            }
        }
        self.body.append(&empty);
    }

    /// `before`: the chapters that were on the page.
    fn show(self: &Rc<Self>, before: &[Chapter]) {
        let chapters = self.chapters.borrow();
        let project = self.seen.borrow().as_ref().and_then(|s| s.project.clone());
        let name = project.as_ref().and_then(|p| p.root.file_name()).map(|n| n.to_string_lossy().into_owned());
        self.name.set_label(&name.unwrap_or_else(|| tr("Project")));
        let last = chapters.iter().max_by_key(|c| c.written_at);
        self.commit.set_label(&last.and_then(|c| c.head.as_deref()).map(|h| h.chars().take(7).collect::<String>()).unwrap_or_default());
        let date = last.and_then(|c| glib::DateTime::from_unix_local(c.written_at as i64).ok())
            .and_then(|d| d.format(&tr("%Y-%m-%d")).ok());
        self.written.set_label(&date.map(|d| trf("Written on {date}", &[("date", &d)])).unwrap_or_default());
        self.note.set_label("");
        let empty = chapters.is_empty();
        drop(chapters);
        self.show_actions();
        if !empty {
            self.show_report(before);
        }
    }

    fn show_report(self: &Rc<Self>, before: &[Chapter]) {
        let chapters = self.chapters.borrow();
        // Saving another chapter leaves the one being read where it was.
        let read = self.chosen.borrow().clone();
        let own = |all: &[Chapter]| all.iter().position(|c| c.name == read);
        let kept = own(before).zip(own(&chapters)).is_some_and(|(a, b)| before[a] == chapters[b]);
        let kept = self.main.borrow().clone().filter(|_| kept);
        clear(&self.body);
        let list = vertical(0);
        let mut rows = Vec::new();
        for (group, entries) in GROUPS {
            let kept: Vec<_> = entries.iter().filter(|e| chapters.iter().any(|c| c.name == e.0)).collect();
            if kept.is_empty() {
                continue;
            }
            let inside = vertical(0);
            inside.add_css_class("fold-content");
            for &&(key, name, about) in &kept {
                let text = vertical(0);
                let first = horizontal(8);
                let title = single_line(&tr(name), "row-name");
                title.set_hexpand(true);
                let mark = single_line(&tr("Review"), "report-review");
                mark.set_visible(false);
                first.append(&title);
                first.append(&mark);
                text.append(&first);
                text.append(&single_line(&tr(about), "row-line"));
                let row = gtk::Button::builder().child(&text).build();
                row.add_css_class("arsenal-row");
                let page = Rc::downgrade(self);
                row.connect_clicked(move |_| {
                    if let Some(page) = page.upgrade() { page.choose(key); }
                });
                inside.append(&row);
                rows.push((key, row, mark));
            }
            list.append(&fold(&tr(group), kept.len(), &inside, true));
        }
        let panel = scroll(&list);
        panel.add_css_class("report-list");
        panel.set_size_request(290, -1);
        // Its rows want all the width there is; the list does not.
        panel.set_hexpand(false);
        self.body.append(&panel);
        let reading = kept.is_some();
        let main = kept.unwrap_or_else(|| {
            let main = vertical(10);
            main.add_css_class("report-main");
            main.set_hexpand(true);
            main
        });
        self.body.append(&main);
        let chosen = self.chosen.borrow().clone();
        let key = rows.iter().find(|(key, ..)| *key == chosen).or(rows.first()).map(|(key, ..)| *key);
        *self.rows.borrow_mut() = rows;
        *self.main.borrow_mut() = Some(main);
        drop(chapters);
        match key {
            Some(key) if reading => self.mark_current(key),
            Some(key) => self.choose(key),
            None => {}
        }
    }

    fn mark_current(&self, key: &str) {
        for (name, row, _) in self.rows.borrow().iter() {
            if *name == key { row.add_css_class("current"); } else { row.remove_css_class("current"); }
        }
        self.show_marks();
    }

    fn choose(self: &Rc<Self>, key: &'static str) {
        *self.chosen.borrow_mut() = key.into();
        self.mark_current(key);
        let (chapters, main) = (self.chapters.borrow(), self.main.borrow());
        let (Some(chapter), Some(main)) = (chapters.iter().find(|c| c.name == key), main.as_ref()) else { return };
        clear(main);
        let heading = horizontal(14);
        let name = single_line(&chapter_name(key), "report-name");
        name.set_hexpand(true);
        let files = single_line("", "report-review");
        let update = crate::personalization::button(t!("Update this chapter"), "action");
        update.set_valign(gtk::Align::Center);
        update.connect_clicked({
            let page = Rc::downgrade(self);
            move |_| if let Some(page) = page.upgrade() { page.request(request_some(&[key.to_string()])) }
        });
        for w in [name.upcast_ref::<gtk::Widget>(), files.upcast_ref(), update.upcast_ref()] {
            heading.append(w);
        }
        main.append(&heading);
        *self.review.borrow_mut() = Some(Review { files, update });
        self.show_marks();
        show_blocks(main, &chapter.blocks, key == "states");
    }
}

pub fn chapter_name(key: &str) -> String {
    GROUPS.iter().flat_map(|g| g.1).find(|e| e.0 == key).map_or_else(|| key.into(), |e| tr(e.1))
}

/// What to ask the agent that works in `cwd`: the whole report, or only the chapters that quote
/// something that changed. Nothing when it is up to date or there is no project. Reads files.
pub fn request_for(cwd: &Path) -> Option<String> {
    let project = project::detect(cwd)?;
    let chapters = report::path(&project).map(|dir| report::chapters(&project, &dir)).unwrap_or_default();
    if chapters.is_empty() {
        return Some(tr(REQUEST));
    }
    let changed = report::changed(&project, &chapters);
    let review: Vec<_> = chapters.iter().zip(changed).filter(|(_, files)| !files.is_empty()).map(|(c, _)| c.name.clone()).collect();
    (!review.is_empty()).then(|| request_some(&review))
}

fn request_some(chapters: &[String]) -> String {
    trf(REQUEST_SOME, &[("names", &chapters.join(", "))])
}

fn changed_files(count: usize) -> String {
    if count == 1 { tr("1 quoted file changed") } else { trf("{count} quoted files changed", &[("count", &count.to_string())]) }
}

fn fold(name: &str, count: usize, inside: &gtk::Box, open: bool) -> gtk::Expander {
    let head = horizontal(8);
    head.append(&single_line(name, "fold-title"));
    head.append(&single_line(&count.to_string(), "hint"));
    let fold = gtk::Expander::builder().label_widget(&head).child(inside).expanded(open).build();
    fold.add_css_class("theme-fold");
    fold
}

#[derive(Debug, PartialEq)]
enum Arrangement {
    Stacked,
    Columns,
    Tabs,
}

/// `fits`: how readable the graph stays, when there is one, with something else below.
fn arrangement(blocks: &[Block], fits: Option<f64>) -> Arrangement {
    let rows: usize = blocks.iter().map(|b| if let Block::Table(t) = b { t.rows.len() } else { 0 }).sum();
    let sequences = blocks.iter().any(|b| matches!(b, Block::Sequence(_)));
    if blocks.len() < 2 {
        Arrangement::Stacked
    } else if sequences || rows > 9 || fits.is_some_and(|scale| scale < 0.8 || rows > 6) {
        Arrangement::Tabs
    } else if rows <= 6 && fits.is_none() && !blocks.iter().all(|b| matches!(b, Block::Table(_))) {
        Arrangement::Columns
    } else if fits.is_none() && rows > 6 && blocks.iter().any(|b| !matches!(b, Block::Table(_))) {
        // A long table needs the whole width.
        Arrangement::Tabs
    } else {
        Arrangement::Stacked
    }
}

fn title(block: &Block) -> &str {
    match block {
        Block::Text(b) => &b.title,
        Block::Table(b) => &b.title,
        Block::Graph(b) => &b.title,
        Block::Sequence(b) => &b.title,
        Block::Api(b) => &b.title,
        Block::Colors(b) => &b.title,
    }
}

/// About how many lines a block takes in half of the page.
fn weight(block: &Block) -> usize {
    let lines = |text: &str| text.chars().count() / 60 + 1;
    2 + match block {
        Block::Text(b) => lines(&b.paragraph) + b.points.iter().map(|p| lines(&p.text)).sum::<usize>(),
        Block::Table(b) => b.rows.iter().map(|r| 1 + r.cells.iter().map(|c| lines(c)).max().unwrap_or(1)).sum(),
        Block::Colors(b) => b.colors.len(),
        _ => 0,
    }
}

fn show_blocks(main: &gtk::Box, blocks: &[Block], states: bool) {
    let mut fits = None;
    let made: Vec<gtk::Widget> = blocks.iter().map(|block| match block {
        Block::Text(b) => text(b).upcast(),
        Block::Table(b) => table(b).upcast(),
        Block::Graph(b) => {
            let sketch = graph::graph(&main.pango_context(), b, states, graph::ROOM);
            fits = Some(sketch.scale(900.0, 380.0));
            framed(&sketch.view()).upcast()
        }
        Block::Sequence(b) => framed(&graph::sequence(&main.pango_context(), b).view()).upcast(),
        Block::Api(b) => api(b).upcast(),
        Block::Colors(b) => colors(b).upcast(),
    }).collect();
    let fills = |b: &Block| matches!(b, Block::Graph(_) | Block::Sequence(_) | Block::Api(_));
    let headed = |block: &Block, widget: &gtk::Widget| {
        let part = vertical(8);
        part.append(&label(title(block), "report-heading"));
        part.append(widget);
        part
    };
    match arrangement(blocks, fits) {
        Arrangement::Tabs => {
            let tabs = horizontal(0);
            tabs.add_css_class("report-tabs");
            let stack = gtk::Stack::builder().vexpand(true).build();
            let mut first: Option<gtk::ToggleButton> = None;
            for (block, widget) in blocks.iter().zip(&made) {
                let page = if fills(block) { widget.clone() } else { scroll(widget).upcast() };
                stack.add_child(&page);
                let tab = gtk::ToggleButton::with_label(title(block));
                tab.add_css_class("tab");
                match &first {
                    Some(first) => tab.set_group(Some(first)),
                    None => {
                        tab.set_active(true);
                        first = Some(tab.clone());
                    }
                }
                let stack = stack.downgrade();
                tab.connect_toggled(move |tab| {
                    if let Some(stack) = stack.upgrade() && tab.is_active() { stack.set_visible_child(&page); }
                });
                tabs.append(&tab);
            }
            main.append(&tabs);
            main.append(&stack);
        }
        Arrangement::Columns => {
            let (left, right) = (vertical(20), vertical(20));
            let mut filled = (0, 0);
            for (block, widget) in blocks.iter().zip(&made) {
                let part = headed(block, widget);
                if filled.0 <= filled.1 {
                    left.append(&part);
                    filled.0 += weight(block);
                } else {
                    right.append(&part);
                    filled.1 += weight(block);
                }
            }
            let both = horizontal(32);
            both.set_homogeneous(true);
            both.append(&left);
            both.append(&right);
            main.append(&scroll(&both));
        }
        Arrangement::Stacked => {
            // A graph takes the height left; everything else scrolls when it does not fit.
            let rest = vertical(16);
            for (block, widget) in blocks.iter().zip(&made) {
                if fills(block) { main.append(widget); } else { rest.append(&headed(block, widget)); }
            }
            if rest.first_child().is_some() {
                let view = scroll(&rest);
                if fits.is_some() {
                    view.set_vexpand(false);
                    view.set_propagate_natural_height(true);
                }
                main.append(&view);
            }
        }
    }
}

fn framed(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let view = gtk::ScrolledWindow::builder().child(child).hexpand(true).vexpand(true).build();
    view.add_css_class("report-frame");
    view
}

/// Where a statement comes from; what has no quotation was inferred by the agent.
fn source(cite: Option<&Cite>, class: &str) -> gtk::Label {
    let from = single_line(&place(cite), if cite.is_some() { class } else { "report-inferred" });
    from.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    from.set_tooltip_text(cite.map(whole).as_deref());
    from
}

fn place(cite: Option<&Cite>) -> String {
    let Some(cite) = cite else { return tr("Inferred") };
    format!("{}:{}", cite.file.rsplit('/').next().unwrap_or(&cite.file), cite.line)
}

/// Markup of a statement followed by where it comes from.
fn with_source(text: &str, from: &str, quoted: bool) -> String {
    format!(
        "{} <span alpha=\"70%\" size=\"smaller\"{}>{}</span>",
        glib::markup_escape_text(text),
        if quoted { " font_family=\"IBM Plex Mono, Cascadia Mono, Consolas, monospace\"" } else { " style=\"italic\"" },
        glib::markup_escape_text(from),
    )
}

fn whole(cite: &Cite) -> String {
    format!("{}:{}\n{}", cite.file, cite.line, cite.text.trim())
}

fn text(data: &Text) -> gtk::Box {
    let part = vertical(8);
    if !data.paragraph.is_empty() {
        part.append(&label(&data.paragraph, "detail-text"));
    }
    for point in &data.points {
        let line = horizontal(8);
        let mark = label("•", "detail-text");
        mark.set_valign(gtk::Align::Start);
        line.append(&mark);
        let said = label("", "detail-text");
        said.set_hexpand(true);
        said.set_markup(&with_source(&point.text, &place(point.cite.as_ref()), point.cite.is_some()));
        said.set_tooltip_text(point.cite.as_ref().map(whole).as_deref());
        line.append(&said);
        part.append(&line);
    }
    part
}

fn table(data: &Table) -> gtk::Grid {
    let grid = gtk::Grid::new();
    grid.add_css_class("sheet-table");
    grid.set_overflow(gtk::Overflow::Hidden);
    grid.set_valign(gtk::Align::Start);
    let last = data.columns.len() as i32;
    let source_name = tr("Source");
    for (column, name) in data.columns.iter().chain([&source_name]).enumerate() {
        let head = label(name, "sheet-column");
        if column > 0 { head.add_css_class("sheet-next"); }
        grid.attach(&head, column as i32, 0, 1, 1);
    }
    for (line, row) in data.rows.iter().enumerate() {
        for (column, cell) in row.cells.iter().enumerate() {
            let text = label(cell, "sheet-cell");
            text.add_css_class(if column == 0 { "sheet-first" } else { "sheet-next" });
            text.set_hexpand(true);
            text.set_width_chars(12);
            text.set_max_width_chars(if column == 0 { 26 } else { 44 });
            grid.attach(&text, column as i32, line as i32 + 1, 1, 1);
        }
        let from = source(row.cite.as_ref(), "report-cite");
        from.add_css_class("sheet-cell");
        from.add_css_class("sheet-next");
        from.set_width_chars(16);
        from.set_max_width_chars(26);
        grid.attach(&from, last, line as i32 + 1, 1, 1);
    }
    grid
}

fn colors(data: &Colors) -> gtk::Grid {
    let grid = gtk::Grid::builder().column_spacing(12).row_spacing(8).build();
    for (line, color) in data.colors.iter().enumerate() {
        let line = line as i32;
        let value = gtk::gdk::RGBA::parse(&color.value).unwrap_or(gtk::gdk::RGBA::TRANSPARENT);
        let swatch = crate::view::TermView::plain(move |_, snap, w, h| {
            snap.append_color(&value, &gtk::graphene::Rect::new(0.0, 0.0, w, h));
        });
        swatch.add_css_class("report-swatch");
        swatch.set_overflow(gtk::Overflow::Hidden);
        swatch.set_valign(gtk::Align::Center);
        grid.attach(&swatch, 0, line, 1, 1);
        grid.attach(&single_line(&color.name, ""), 1, line, 1, 1);
        grid.attach(&single_line(&color.value, "report-mono"), 2, line, 1, 1);
        grid.attach(&source(Some(&color.cite), "report-cite"), 3, line, 1, 1);
    }
    grid
}

fn show_operation(into: &gtk::Box, op: &Operation) {
    clear(into);
    let name = label(&op.name, "report-heading");
    name.add_css_class("report-mono");
    into.append(&name);
    into.append(&label(&op.summary, "detail-text"));
    let nothing = [tr("none")];
    for (heading, lines) in [(t!("Parameters"), &op.parameters), (t!("Response"), &op.response), (t!("Errors"), &op.errors)] {
        into.append(&label(&tr(heading), "row-name"));
        for line in if lines.is_empty() { &nothing[..] } else { lines } {
            into.append(&label(line, "report-mono"));
        }
    }
    into.append(&label(&tr("Implementation"), "row-name"));
    let from = label(&format!("{}:{}", op.cite.file, op.cite.line), "report-cite");
    from.set_selectable(true);
    into.append(&from);
}

fn api(data: &Api) -> gtk::Box {
    let all = horizontal(12);
    all.set_vexpand(true);
    let pane = |child: &gtk::Box| {
        child.add_css_class("report-pane");
        let view = scroll(child);
        view.add_css_class("report-frame");
        view
    };
    let detail = vertical(8);
    let list = vertical(0);
    let operations: Rc<Vec<Operation>> = Rc::new(data.operations.clone());
    let buttons: Rc<RefCell<Vec<gtk::Button>>> = Rc::default();
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    for (i, op) in data.operations.iter().enumerate() {
        match groups.iter_mut().find(|(name, _)| *name == op.group) {
            Some((_, own)) => own.push(i),
            None => groups.push((&op.group, vec![i])),
        }
    }
    let mut first = None;
    for (order, (group, own)) in groups.iter().enumerate() {
        let inside = vertical(0);
        inside.add_css_class("fold-content");
        for &i in own {
            let row = gtk::Button::builder().child(&single_line(&operations[i].name, "report-mono")).build();
            row.add_css_class("report-operation");
            let (operations, detail, others) = (operations.clone(), detail.downgrade(), Rc::downgrade(&buttons));
            row.connect_clicked(move |row| {
                let (Some(detail), Some(others)) = (detail.upgrade(), others.upgrade()) else { return };
                for other in others.borrow().iter() { other.remove_css_class("current"); }
                row.add_css_class("current");
                show_operation(&detail, &operations[i]);
            });
            inside.append(&row);
            first.get_or_insert_with(|| row.clone());
            buttons.borrow_mut().push(row);
        }
        list.append(&fold(group, own.len(), &inside, order == 0));
    }
    let list = pane(&list);
    list.set_size_request(270, -1);
    // The list keeps its buttons alive; they only look at each other.
    list.connect_destroy(move |_| buttons.borrow_mut().clear());
    let detail = pane(&detail);
    detail.set_hexpand(true);
    all.append(&list);
    all.append(&detail);
    if !data.protocol.is_empty() {
        let facts = vertical(10);
        facts.append(&label(&tr("Protocol"), "report-heading"));
        for fact in &data.protocol {
            let one = vertical(1);
            one.append(&label(&fact.name, "row-line"));
            one.append(&label(&fact.value, ""));
            facts.append(&one);
        }
        let facts = pane(&facts);
        facts.set_size_request(230, -1);
        all.append(&facts);
    }
    if let Some(first) = first {
        first.emit_clicked();
    }
    all
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_chapter_has_its_place_in_the_list() {
        let listed: Vec<_> = GROUPS.iter().flat_map(|g| g.1).map(|e| e.0).collect();
        assert_eq!(listed, report::CHAPTERS);
    }

    #[test]
    fn blocks_share_the_screen_only_when_they_fit() {
        let table = |rows: usize| Block::Table(Table {
            title: "T".into(),
            columns: vec!["A".into()],
            rows: (0..rows).map(|_| report::Row { cells: vec!["x".into()], cite: None }).collect(),
        });
        let text = || Block::Text(Text { title: "T".into(), paragraph: "p".into(), points: vec![] });
        let graph = || Block::Graph(report::Graph { title: "G".into(), nodes: vec![], edges: vec![] });
        assert_eq!(arrangement(&[table(9)], None), Arrangement::Stacked);
        assert_eq!(arrangement(&[table(4), table(4)], None), Arrangement::Stacked);
        assert_eq!(arrangement(&[table(5), table(7)], None), Arrangement::Tabs);
        assert_eq!(arrangement(&[text(), table(5)], None), Arrangement::Columns);
        assert_eq!(arrangement(&[text(), table(7)], None), Arrangement::Tabs);
        assert_eq!(arrangement(&[graph(), table(5)], Some(1.0)), Arrangement::Stacked);
        assert_eq!(arrangement(&[graph(), table(5)], Some(0.6)), Arrangement::Tabs);
        assert_eq!(arrangement(&[graph(), table(9)], Some(1.0)), Arrangement::Tabs);
    }
}
