//! The technical report of the project of the terminal in use: what `wyss-panel report` kept.
mod diagram;
mod graph;

use crate::i18n::{tr, trf};
use crate::personalization::{clear, horizontal, label, scroll, single_line, vertical};
use crate::t;
use gtk::{gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};
use wyss_console::project::report::{self, Api, Block, Chapter, Cite, Colors, Operation, Table, Text};
use wyss_console::project::{self, Project};

pub const CSS: &str = include_str!("report.css");
pub const REQUEST: &str = t!(
    "Write the technical report of this project in English: run wyss-panel report guide and follow what it says"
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
}

struct Page {
    name: gtk::Label,
    commit: gtk::Label,
    written: gtk::Label,
    update: gtk::Button,
    hint: gtk::Label,
    body: gtk::Box,
    rows: RefCell<Vec<(&'static str, gtk::Button)>>,
    main: RefCell<Option<gtk::Box>>,
    chapters: RefCell<Vec<Chapter>>,
    seen: RefCell<Option<Seen>>,
    reading: Cell<bool>,
    agent: Cell<Option<bool>>,
    chosen: RefCell<String>,
    context: Box<dyn Fn() -> Context>,
    ask: Rc<dyn Fn()>,
}

pub fn build(context: impl Fn() -> Context + 'static, ask: impl Fn() + 'static) -> gtk::Box {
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
    for w in [name.upcast_ref::<gtk::Widget>(), commit.upcast_ref(), written.upcast_ref(), hint.upcast_ref(), update.upcast_ref()] {
        heading.append(w);
    }
    heading.append(&crate::console::window_buttons());
    let handle = gtk::WindowHandle::new();
    handle.set_child(Some(&heading));
    root.append(&handle);
    let body = horizontal(0);
    body.set_vexpand(true);
    root.append(&body);

    let ask: Rc<dyn Fn()> = Rc::new(ask);
    update.connect_clicked({
        let ask = ask.clone();
        move |_| ask()
    });
    let page = Rc::new(Page {
        name, commit, written, update, hint, body, ask,
        rows: RefCell::default(),
        main: RefCell::default(),
        chapters: RefCell::default(),
        seen: RefCell::default(),
        reading: Cell::new(false),
        agent: Cell::new(None),
        chosen: RefCell::new("overview".into()),
        context: Box::new(context),
    });
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    root.connect_map({
        let timer = timer.clone();
        move |_| {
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
        let (page, before) = (self.clone(), self.seen.borrow().clone());
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || {
                let project = context.cwd.as_deref().and_then(project::detect);
                let dir = project.as_ref().and_then(report::path);
                let seen = Seen { stamp: dir.as_deref().and_then(report::stamp), project };
                if before.as_ref() == Some(&seen) {
                    return None;
                }
                let chapters = seen.project.as_ref().zip(dir).map(|(p, dir)| report::chapters(p, &dir)).unwrap_or_default();
                Some((seen, chapters))
            }).await;
            page.reading.set(false);
            if let Ok(Some((seen, chapters))) = found {
                *page.seen.borrow_mut() = Some(seen);
                *page.chapters.borrow_mut() = chapters;
                page.show();
            }
        });
    }

    fn show_actions(&self) {
        let (written, agent) = (!self.chapters.borrow().is_empty(), self.agent.get() == Some(true));
        self.update.set_visible(written && agent);
        self.hint.set_visible(written && !agent);
        self.hint.set_label(&tr("Open an agent in this folder to update it"));
        if !written && self.seen.borrow().is_some() {
            self.show_empty();
        }
    }

    fn show_empty(&self) {
        clear(&self.body);
        self.rows.borrow_mut().clear();
        *self.main.borrow_mut() = None;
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
                let ask = self.ask.clone();
                button.connect_clicked(move |_| ask());
                empty.append(&button);
            } else {
                say(t!("Open an agent in this folder to generate it"), "hint");
            }
        }
        self.body.append(&empty);
    }

    fn show(self: &Rc<Self>) {
        let chapters = self.chapters.borrow();
        let project = self.seen.borrow().as_ref().and_then(|s| s.project.clone());
        let name = project.as_ref().and_then(|p| p.root.file_name()).map(|n| n.to_string_lossy().into_owned());
        self.name.set_label(&name.unwrap_or_else(|| tr("Project")));
        let last = chapters.iter().max_by_key(|c| c.written_at);
        self.commit.set_label(&last.and_then(|c| c.head.as_deref()).map(|h| h.chars().take(7).collect::<String>()).unwrap_or_default());
        let date = last.and_then(|c| glib::DateTime::from_unix_local(c.written_at as i64).ok())
            .and_then(|d| d.format(&tr("%Y-%m-%d")).ok());
        self.written.set_label(&date.map(|d| trf("Written on {date}", &[("date", &d)])).unwrap_or_default());
        let empty = chapters.is_empty();
        drop(chapters);
        self.show_actions();
        if !empty {
            self.show_report();
        }
    }

    fn show_report(self: &Rc<Self>) {
        clear(&self.body);
        let chapters = self.chapters.borrow();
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
                text.append(&single_line(&tr(name), "row-name"));
                text.append(&single_line(&tr(about), "row-line"));
                let row = gtk::Button::builder().child(&text).build();
                row.add_css_class("arsenal-row");
                let page = Rc::downgrade(self);
                row.connect_clicked(move |_| {
                    if let Some(page) = page.upgrade() { page.choose(key); }
                });
                inside.append(&row);
                rows.push((key, row));
            }
            list.append(&fold(&tr(group), kept.len(), &inside, true));
        }
        let panel = scroll(&list);
        panel.add_css_class("report-list");
        panel.set_size_request(290, -1);
        self.body.append(&panel);
        let main = vertical(10);
        main.add_css_class("report-main");
        main.set_hexpand(true);
        self.body.append(&main);
        let chosen = self.chosen.borrow().clone();
        let key = rows.iter().find(|(key, _)| *key == chosen).or(rows.first()).map(|(key, _)| *key);
        *self.rows.borrow_mut() = rows;
        *self.main.borrow_mut() = Some(main);
        drop(chapters);
        if let Some(key) = key {
            self.choose(key);
        }
    }

    fn choose(&self, key: &'static str) {
        *self.chosen.borrow_mut() = key.into();
        for (name, row) in self.rows.borrow().iter() {
            if *name == key { row.add_css_class("current"); } else { row.remove_css_class("current"); }
        }
        let (chapters, main) = (self.chapters.borrow(), self.main.borrow());
        let (Some(chapter), Some(main)) = (chapters.iter().find(|c| c.name == key), main.as_ref()) else { return };
        clear(main);
        let name = GROUPS.iter().flat_map(|g| g.1).find(|e| e.0 == key).map_or(key, |e| e.1);
        main.append(&single_line(&tr(name), "report-name"));
        show_blocks(main, &chapter.blocks, key == "states");
    }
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
            let picture = graph::graph(main, b, states);
            fits = Some(picture.scale(900.0, 380.0));
            framed(&picture.view).upcast()
        }
        Block::Sequence(b) => framed(&graph::sequence(main, b)).upcast(),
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
        let from = place(point.cite.as_ref());
        said.set_markup(&format!(
            "{} <span alpha=\"70%\" size=\"smaller\"{}>{}</span>",
            glib::markup_escape_text(&point.text),
            if point.cite.is_some() { " font_family=\"IBM Plex Mono, Cascadia Mono, Consolas, monospace\"" } else { " style=\"italic\"" },
            glib::markup_escape_text(&from),
        ));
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
