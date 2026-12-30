//! The text of a file, or what changed in it, with the numbers of its lines. Lines are chosen with
//! the mouse, on the text or on the numbers.
use crate::i18n::tr;
use crate::theme;
use crate::view::TermView;
use gtk::{gdk, graphene, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wyss_console::project::map::{Compared, Side, compared};

/// A longer line is not written by a person: drawing it whole would stop the window.
const LONGEST: usize = 2000;

pub enum Text<'a> {
    Whole(&'a str),
    /// What git compared.
    Changes(&'a str),
    /// All of it is new.
    New(&'a str),
}

pub struct Reader {
    pub root: gtk::ScrolledWindow,
    view: gtk::TextView,
    gutter: TermView,
    lines: RefCell<Vec<(Side, Option<usize>)>>,
}

impl Reader {
    pub fn new(chosen: impl Fn() + 'static) -> Rc<Self> {
        let view = gtk::TextView::builder().editable(false).cursor_visible(false).monospace(true).left_margin(10).right_margin(16).top_margin(6).bottom_margin(16).build();
        view.add_css_class("explorer-text");
        let root = gtk::ScrolledWindow::builder().child(&view).vexpand(true).hexpand(true).build();
        let reader = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let weak = weak.clone();
            Self {
                root, view,
                gutter: TermView::plain(move |me, snap, w, _| if let Some(r) = weak.upgrade() { r.numbers(me, snap, w) }),
                lines: RefCell::default(),
            }
        });
        reader.gutter.set_can_target(true);
        reader.gutter.add_css_class("explorer-numbers");
        reader.view.set_gutter(gtk::TextWindowType::Left, Some(&reader.gutter));
        let buffer = reader.view.buffer();
        for name in ["added", "removed", "gap", "found"] { buffer.create_tag(Some(name), &[]); }
        reader.root.vadjustment().connect_value_changed({
            let gutter = reader.gutter.downgrade();
            move |_| if let Some(g) = gutter.upgrade() { g.queue_draw() }
        });
        let from = Rc::new(Cell::new(0));
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin({
            let (r, from) = (Rc::downgrade(&reader), from.clone());
            move |g, _, y| if let Some(r) = r.upgrade() {
                // Or the text under it takes the drag as its own.
                g.set_state(gtk::EventSequenceState::Claimed);
                from.set(r.line_at(y)); r.choose(from.get(), from.get());
            }
        });
        drag.connect_drag_update({
            let r = Rc::downgrade(&reader);
            move |g, _, dy| if let (Some(r), Some((_, y))) = (r.upgrade(), g.start_point()) { r.choose(from.get(), r.line_at(y + dy)) }
        });
        reader.gutter.add_controller(drag);
        buffer.connect_mark_set(move |_, _, mark| if mark.name().is_some_and(|n| n == "insert" || n == "selection_bound") { chosen() });
        reader
    }

    fn line_at(&self, y: f64) -> i32 {
        let (_, y) = self.view.window_to_buffer_coords(gtk::TextWindowType::Left, 0, y as i32);
        self.view.line_at_y(y).0.line()
    }

    fn choose(&self, a: i32, b: i32) {
        let buffer = self.view.buffer();
        let start = buffer.iter_at_line(a.min(b)).unwrap_or_else(|| buffer.start_iter());
        let mut end = buffer.iter_at_line(a.max(b)).unwrap_or_else(|| buffer.end_iter());
        if !end.ends_line() { end.forward_to_line_end(); }
        buffer.select_range(&start, &end);
    }

    /// `query`, in lowercase, is marked, and the first one is brought into view.
    pub fn show(&self, text: Text, query: &str) {
        self.paint();
        let whole = |side: Side, text: &'_ str| text.lines().enumerate().map(|(i, _)| (side, Some(i + 1))).collect::<Vec<_>>();
        let (lines, texts): (Vec<_>, Vec<&str>) = match text {
            Text::Whole(t) => (whole(Side::Same, t), t.lines().collect()),
            Text::New(t) => (whole(Side::Added, t), t.lines().collect()),
            Text::Changes(t) => compared(t).into_iter().map(|Compared { side, number, text }| ((side, number), text)).unzip(),
        };
        let short: Vec<String> = texts.iter().map(|t| match t.char_indices().nth(LONGEST) { Some((at, _)) => format!("{}…", &t[..at]), None => (*t).to_owned() }).collect();
        let digits = lines.iter().filter_map(|l| l.1).max().unwrap_or(1).to_string().len().max(3);
        let changes = lines.iter().any(|l| l.0 != Side::Same);
        self.gutter.set_size_request(18 + (digits as i32 + if changes { 2 } else { 0 }) * 8, -1);
        *self.lines.borrow_mut() = lines;
        let buffer = self.view.buffer();
        buffer.set_text(&short.join("\n"));
        for (i, (side, _)) in self.lines.borrow().iter().enumerate() {
            let tag = match side { Side::Same => continue, Side::Added => "added", Side::Removed => "removed", Side::Gap => "gap" };
            let Some(start) = buffer.iter_at_line(i as i32) else { break };
            let mut end = start;
            end.forward_line();
            buffer.apply_tag_by_name(tag, &start, &end);
        }
        let mut first = buffer.start_iter();
        if query.chars().count() > 1 {
            let mut at = buffer.start_iter();
            let mut found = false;
            while let Some((start, end)) = at.forward_search(query, gtk::TextSearchFlags::CASE_INSENSITIVE, None) {
                buffer.apply_tag_by_name("found", &start, &end);
                if !found { first = start; found = true }
                at = end;
            }
        }
        buffer.place_cursor(&first);
        let mark = buffer.create_mark(None, &first, true);
        self.view.scroll_to_mark(&mark, 0.0, true, 0.0, 0.3);
        self.gutter.queue_draw();
    }

    /// The colors of the theme in force.
    fn paint(&self) {
        let ink = |name: &str, alpha: f32| gdk::RGBA::parse(theme::token(theme::current(), name).expect("a token")).expect("a color").with_alpha(alpha);
        let table = self.view.buffer().tag_table();
        let tag = |name: &str| table.lookup(name).expect("made with the view");
        tag("added").set_paragraph_background_rgba(Some(&ink("ok", 0.14)));
        tag("removed").set_paragraph_background_rgba(Some(&ink("error", 0.15)));
        tag("gap").set_paragraph_background_rgba(Some(&ink("text", 0.05)));
        tag("found").set_background_rgba(Some(&ink("warn", 0.4)));
    }

    fn numbers(&self, me: &TermView, snap: &gtk::Snapshot, w: f32) {
        let (lines, seen) = (self.lines.borrow(), self.view.visible_rect());
        let (mut at, _) = self.view.line_at_y(seen.y());
        let color = me.color();
        let layout = me.create_pango_layout(None);
        loop {
            let (y, h) = self.view.line_yrange(&at);
            if y > seen.y() + seen.height() { break }
            let Some((side, number)) = lines.get(at.line() as usize) else { break };
            let (_, y) = self.view.buffer_to_window_coords(gtk::TextWindowType::Left, 0, y);
            let put = |text: &str, right: f32| {
                layout.set_text(text);
                let (tw, th) = layout.pixel_size();
                snap.save();
                snap.translate(&graphene::Point::new(right - tw as f32, y as f32 + (h - th) as f32 / 2.0));
                snap.append_layout(&layout, &color);
                snap.restore();
            };
            let sign = match side { Side::Added => "+", Side::Removed => "−", Side::Gap => "⋯", Side::Same => "" };
            if !sign.is_empty() { put(sign, w - 2.0) }
            if let Some(n) = number { put(&n.to_string(), if lines.iter().any(|l| l.0 != Side::Same) { w - 18.0 } else { w - 4.0 }) }
            if !at.forward_line() { break }
        }
    }

    /// The lines chosen, as they are numbered in the file.
    /// Nothing is chosen in what is not read yet.
    pub fn clear(&self) {
        self.lines.take();
        self.view.buffer().set_text("");
    }

    pub fn range(&self) -> Option<(usize, usize)> {
        let (start, end) = self.view.buffer().selection_bounds()?;
        // Up to the start of a line does not take that line.
        let last = end.line() - i32::from(end.starts_line() && end.line() > start.line());
        let lines = self.lines.borrow();
        let mut numbers = lines.get(start.line() as usize..=last as usize)?.iter().filter_map(|l| l.1);
        let first = numbers.next()?;
        Some((first, numbers.next_back().unwrap_or(first)))
    }
}

/// What to say in place of the text.
pub fn notice(text: &str) -> gtk::Label {
    let label = crate::personalization::label(&tr(text), "detail-empty");
    label.set_halign(gtk::Align::Center);
    label.set_valign(gtk::Align::Center);
    label.set_vexpand(true);
    label.set_hexpand(true);
    label.set_justify(gtk::Justification::Center);
    label.set_ellipsize(pango::EllipsizeMode::None);
    label
}
