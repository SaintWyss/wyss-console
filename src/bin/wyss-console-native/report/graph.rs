//! Draws the graphs and sequences of a report in the colors of the theme.
use super::diagram::{self, Drawing, Link, Point, Rect, Shape};
use crate::view::TermView;
use gtk::{gdk, graphene, gsk, pango, prelude::*};
use wyss_console::project::report::{EdgeKind, Graph, Node, Sequence, Step};

const MONO: &str = "IBM Plex Mono, Cascadia Mono, Consolas, monospace";
const SANS: &str = "IBM Plex Sans, Inter, Segoe UI, sans-serif";
const LINE: f64 = 16.0;
/// Below this the text would be too small: the frame scrolls instead.
const SMALLEST: f64 = 0.63;
/// The room of a diagram in a window of 1280 × 768, the one to fit in.
pub const ROOM: (f64, f64) = (890.0, 560.0);

#[derive(Clone, Copy, PartialEq)]
enum Ink {
    Kind,
    Name,
    Detail,
    Code,
    Text,
}

fn font(ink: Ink) -> pango::FontDescription {
    let (family, size) = match ink {
        Ink::Kind => (SANS, 11.5),
        Ink::Name => (MONO, 13.0),
        Ink::Detail | Ink::Text => (SANS, 12.5),
        Ink::Code => (MONO, 11.5),
    };
    let mut font = pango::FontDescription::new();
    font.set_family(family);
    font.set_absolute_size(size * f64::from(pango::SCALE));
    if ink == Ink::Name {
        font.set_weight(pango::Weight::Bold);
    }
    font
}

struct Pen {
    context: pango::Context,
}

impl Pen {
    fn layout(&self, text: &str, ink: Ink) -> pango::Layout {
        let layout = pango::Layout::new(&self.context);
        layout.set_font_description(Some(&font(ink)));
        layout.set_text(text);
        layout
    }

    fn width(&self, text: &str, ink: Ink) -> f64 {
        f64::from(self.layout(text, ink).pixel_size().0)
    }
}

/// The text of a box, measured: (text, style, top, centered).
struct Card {
    lines: Vec<(String, Ink, f64, bool)>,
    rules: Vec<f64>,
    height: f64,
    width: f64,
    rounded: bool,
}

fn card(node: &Node, rounded: bool, pen: &Pen) -> Card {
    let (mut lines, mut rules, mut y) = (Vec::new(), Vec::new(), 6.0);
    if !node.kind.is_empty() && !rounded {
        lines.push((format!("«{}»", node.kind), Ink::Kind, y, true));
        y += 15.0;
    }
    let name = if node.initial { format!("{} ●", node.name) } else { node.name.clone() };
    lines.push((name, Ink::Name, y, true));
    y += 20.0;
    for detail in &node.detail {
        lines.push((detail.clone(), Ink::Detail, y, true));
        y += LINE;
    }
    for group in [&node.attributes, &node.operations] {
        if !group.is_empty() {
            y += 4.0;
            rules.push(y);
            y += 4.0;
            for line in group {
                lines.push((line.clone(), Ink::Code, y, false));
                y += LINE;
            }
        }
    }
    let width = lines.iter().map(|(text, ink, ..)| pen.width(text, *ink)).fold(72.0, f64::max) + 24.0;
    Card { lines, rules, height: y + 6.0, width, rounded }
}

fn point((x, y): Point) -> graphene::Point {
    graphene::Point::new(x as f32, y as f32)
}

fn alpha(color: &gdk::RGBA, alpha: f32) -> gdk::RGBA {
    gdk::RGBA::new(color.red(), color.green(), color.blue(), color.alpha() * alpha)
}

fn write(snap: &gtk::Snapshot, layout: &pango::Layout, x: f64, y: f64, color: &gdk::RGBA) {
    snap.save();
    snap.translate(&point((x, y)));
    snap.append_layout(layout, color);
    snap.restore();
}

fn stroke(snap: &gtk::Snapshot, points: &[Point], dashed: bool, color: &gdk::RGBA) {
    let path = gsk::PathBuilder::new();
    for (i, p) in points.iter().enumerate() {
        if i == 0 { path.move_to(p.0 as f32, p.1 as f32) } else { path.line_to(p.0 as f32, p.1 as f32) }
    }
    let line = gsk::Stroke::new(1.3);
    if dashed {
        line.set_dash(&[5.0, 4.0]);
    }
    snap.append_stroke(&path.to_path(), &line, color);
}

#[derive(Clone, Copy)]
enum Tip {
    Open,
    Full,
    Triangle,
    Diamond,
}

/// The mark at `to` of a line that arrives from `from`.
fn tip(snap: &gtk::Snapshot, from: Point, to: Point, tip: Tip, color: &gdk::RGBA) {
    let length = (to.0 - from.0).hypot(to.1 - from.1).max(0.01);
    let (ux, uy) = ((to.0 - from.0) / length, (to.1 - from.1) / length);
    let at = |back: f64, aside: f64| (to.0 - ux * back - uy * aside, to.1 - uy * back + ux * aside);
    let points = match tip {
        Tip::Open => return stroke(snap, &[at(8.0, 4.0), to, at(8.0, -4.0)], false, color),
        Tip::Full => vec![to, at(8.0, 4.0), at(8.0, -4.0)],
        Tip::Triangle => vec![to, at(11.0, 6.0), at(11.0, -6.0)],
        Tip::Diamond => vec![to, at(6.0, 4.0), at(12.0, 0.0), at(6.0, -4.0)],
    };
    let path = gsk::PathBuilder::new();
    path.move_to(points[0].0 as f32, points[0].1 as f32);
    for p in &points[1..] {
        path.line_to(p.0 as f32, p.1 as f32);
    }
    path.close();
    snap.append_fill(&path.to_path(), gsk::FillRule::Winding, color);
}

fn frame(snap: &gtk::Snapshot, r: &Rect, radius: f32, color: &gdk::RGBA) {
    let rect = graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32);
    let round = gsk::RoundedRect::from_rect(rect, radius);
    let path = gsk::PathBuilder::new();
    path.add_rounded_rect(&round);
    snap.append_fill(&path.to_path(), gsk::FillRule::Winding, &alpha(color, 0.05));
    snap.append_border(&round, &[1.0; 4], &[alpha(color, 0.45); 4]);
}

type Paint = Box<dyn Fn(&pango::Context, &gtk::Snapshot, &gdk::RGBA)>;

/// A drawing of `width` × `height` units, for the screen and for paper.
pub struct Sketch {
    pub width: f64,
    pub height: f64,
    name: String,
    pub paint: Paint,
}

impl Sketch {
    pub fn scale(&self, width: f64, height: f64) -> f64 {
        (width / self.width).min(height / self.height)
    }

    /// A widget that scales it to the room it gets, and centers it.
    pub fn view(self) -> TermView {
        let Self { width, height, name, paint } = self;
        canvas(width, height, &name, paint)
    }
}

fn canvas(width: f64, height: f64, name: &str, paint: Paint) -> TermView {
    let view = TermView::plain(move |me, snap, w, h| {
        let scale = (f64::from(w) / width).min(f64::from(h) / height).min(1.25);
        snap.save();
        snap.translate(&point(((f64::from(w) - width * scale) / 2.0, (f64::from(h) - height * scale) / 2.0)));
        snap.scale(scale as f32, scale as f32);
        paint(&me.pango_context(), snap, &me.color());
        snap.restore();
    });
    view.set_size_request((width * SMALLEST) as i32, (height * SMALLEST) as i32);
    view.set_hexpand(true);
    view.set_vexpand(true);
    view.update_property(&[gtk::accessible::Property::Label(name)]);
    view
}

/// `states`: rounded boxes, without their kind.
pub fn graph(context: &pango::Context, data: &Graph, states: bool, room: (f64, f64)) -> Sketch {
    let pen = Pen { context: context.clone() };
    let cards: Vec<Card> = data.nodes.iter().map(|n| card(n, states, &pen)).collect();
    let place = |id: &str| data.nodes.iter().position(|n| n.id == id).unwrap_or(0);
    let shapes: Vec<Shape> = cards.iter().zip(&data.nodes).map(|(c, n)| Shape { w: c.width, h: c.height, initial: n.initial }).collect();
    let links: Vec<Link> = data.edges.iter().map(|e| Link {
        from: place(&e.from),
        to: place(&e.to),
        text: if e.text.is_empty() { 0.0 } else { pen.width(&e.text, Ink::Text) },
    }).collect();
    let drawing = diagram::draw(&shapes, &links, room.0, room.1);
    let edges: Vec<(EdgeKind, String)> = data.edges.iter().map(|e| (e.kind, e.text.clone())).collect();
    let names: Vec<_> = data.nodes.iter().map(|n| n.name.as_str()).collect();
    let name = format!("{}: {}", data.title, names.join(", "));
    let (width, height) = (drawing.width, drawing.height);
    let paint = Box::new(move |context: &pango::Context, snap: &gtk::Snapshot, color: &gdk::RGBA| {
        paint(&Pen { context: context.clone() }, snap, &drawing, &cards, &edges, color);
    });
    Sketch { width, height, name, paint }
}

fn paint(pen: &Pen, snap: &gtk::Snapshot, d: &Drawing, cards: &[Card], edges: &[(EdgeKind, String)], color: &gdk::RGBA) {
    let (soft, muted) = (alpha(color, 0.7), alpha(color, 0.72));
    for (points, (kind, _)) in d.lines.iter().zip(edges) {
        let [first, second, ..] = points[..] else { continue };
        let last = points.len() - 1;
        stroke(snap, points, matches!(kind, EdgeKind::Uses | EdgeKind::Inherits), &soft);
        match kind {
            EdgeKind::Contains => tip(snap, second, first, Tip::Diamond, &soft),
            EdgeKind::Inherits => tip(snap, points[last - 1], points[last], Tip::Triangle, &soft),
            EdgeKind::References => {}
            _ => tip(snap, points[last - 1], points[last], Tip::Open, &soft),
        }
    }
    for (at, (_, text)) in d.labels.iter().zip(edges) {
        if let Some((x, y)) = at {
            let layout = pen.layout(text, Ink::Text);
            write(snap, &layout, x - f64::from(layout.pixel_size().0) / 2.0, y - 13.0, color);
        }
    }
    for (r, card) in d.boxes.iter().zip(cards) {
        frame(snap, r, if card.rounded { 14.0 } else { 4.0 }, color);
        // A box made taller for its lines keeps its text in the middle, unless it has compartments.
        let down = if card.rules.is_empty() { (r.h - card.height) / 2.0 } else { 0.0 };
        for (text, ink, y, centered) in &card.lines {
            let layout = pen.layout(text, *ink);
            let x = if *centered { r.x + (r.w - f64::from(layout.pixel_size().0)) / 2.0 } else { r.x + 12.0 };
            write(snap, &layout, x, r.y + y + down, if matches!(ink, Ink::Name | Ink::Code) { color } else { &muted });
        }
        for y in &card.rules {
            stroke(snap, &[(r.x, r.y + y), (r.x + r.w, r.y + y)], false, &alpha(color, 0.25));
        }
    }
}

/// Where each participant goes: as close as the texts, each `(from, to, room)`, allow. A long text
/// only widens the columns it goes over.
fn columns(count: usize, mut texts: Vec<(usize, usize, f64)>) -> Vec<f64> {
    let mut gaps = vec![190.0; count - 1];
    texts.sort_by_key(|(from, to, _)| to - from);
    for (from, to, room) in texts.into_iter().filter(|(from, to, _)| from < to) {
        let short = room - gaps[from..to].iter().sum::<f64>();
        if short > 0.0 {
            gaps[from..to].iter_mut().for_each(|gap| *gap += short / (to - from) as f64);
        }
    }
    std::iter::once(0.0).chain(gaps.iter().scan(0.0, |at, gap| { *at += gap; Some(*at) })).collect()
}

pub fn sequence(context: &pango::Context, data: &Sequence) -> Sketch {
    const EDGE: f64 = 100.0;
    const ROW: f64 = 32.0;
    enum Row {
        Section(String),
        Message { from: f64, to: f64, text: String, reply: bool },
    }
    let pen = Pen { context: context.clone() };
    let place = |name: &str| data.participants.iter().position(|p| p == name).unwrap_or(0);
    let last = data.participants.len() - 1;
    let texts: Vec<(usize, usize, f64)> = data.steps.iter().filter_map(|step| {
        let Step::Message(m) = step else { return None };
        let (from, to, long) = (place(&m.from), place(&m.to), pen.width(&m.text, Ink::Text));
        Some(if from != to {
            (from.min(to), from.max(to), long + 30.0)
        } else if from * 2 <= last {
            // A message to itself is written over the columns of its wider side.
            (from, last, long + 50.0 - EDGE)
        } else {
            (0, from, long + 50.0 - EDGE)
        })
    }).collect();
    let columns: Vec<f64> = columns(last + 1, texts).into_iter().map(|x| EDGE + x).collect();
    let wide = columns[last] + EDGE;
    let column = |name: &str| columns[place(name)];
    let rows: Vec<Row> = data.steps.iter().map(|step| match step {
        Step::Section(s) => Row::Section(s.section.clone()),
        Step::Message(m) => Row::Message { from: column(&m.from), to: column(&m.to), text: m.text.clone(), reply: m.reply },
    }).collect();
    let height = 78.0 + ROW * rows.len() as f64;
    let heads: Vec<(f64, String)> = data.participants.iter().map(|p| (column(p), p.clone())).collect();
    let name = format!("{}: {}", data.title, data.participants.join(", "));
    let paint = Box::new(move |context: &pango::Context, snap: &gtk::Snapshot, color: &gdk::RGBA| {
        let pen = Pen { context: context.clone() };
        let (soft, faint) = (alpha(color, 0.7), alpha(color, 0.25));
        for (x, text) in &heads {
            stroke(snap, &[(*x, 40.0), (*x, height - 8.0)], true, &faint);
            frame(snap, &Rect { x: x - 88.0, y: 6.0, w: 176.0, h: 34.0 }, 4.0, color);
            let layout = pen.layout(text, Ink::Name);
            write(snap, &layout, x - f64::from(layout.pixel_size().0) / 2.0, 14.0, color);
        }
        for (i, row) in rows.iter().enumerate() {
            let y = 78.0 + ROW * i as f64;
            match row {
                Row::Section(text) => {
                    stroke(snap, &[(10.0, y - 14.0), (wide - 10.0, y - 14.0)], false, &faint);
                    write(snap, &pen.layout(text, Ink::Code), 14.0, y - 10.0, &soft);
                }
                Row::Message { from, to, text, reply } => {
                    let layout = pen.layout(text, Ink::Text);
                    let long = f64::from(layout.pixel_size().0);
                    if from == to {
                        // The last participant has no room to its right.
                        let way = if from + 42.0 + long > wide { -1.0 } else { 1.0 };
                        stroke(snap, &[(*from, y - 7.0), (from + way * 34.0, y - 7.0), (from + way * 34.0, y + 6.0), (*from, y + 6.0)], false, &soft);
                        tip(snap, (from + way * 34.0, y + 6.0), (*from, y + 6.0), Tip::Full, &soft);
                        write(snap, &layout, if way > 0.0 { from + 42.0 } else { from - 42.0 - long }, y - 9.0, color);
                    } else {
                        stroke(snap, &[(*from, y), (*to, y)], *reply, &soft);
                        tip(snap, (*from, y), (*to, y), if *reply { Tip::Open } else { Tip::Full }, &soft);
                        write(snap, &layout, (from + to - long) / 2.0, y - 18.0, color);
                    }
                }
            }
        }
    });
    Sketch { width: wide, height, name, paint }
}

#[cfg(test)]
mod tests {
    use super::columns;

    #[test]
    fn a_long_text_widens_only_its_columns() {
        assert_eq!(columns(4, vec![(0, 2, 300.0), (2, 3, 310.0)]), [0.0, 190.0, 380.0, 690.0]);
        assert_eq!(columns(3, vec![(0, 2, 500.0), (0, 1, 210.0)]), [0.0, 260.0, 500.0]);
        assert_eq!(columns(1, vec![(0, 0, 900.0)]), [0.0]);
    }
}
