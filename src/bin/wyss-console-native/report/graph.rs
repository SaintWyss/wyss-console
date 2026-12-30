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
pub enum Ink {
    Kind,
    Name,
    Detail,
    Code,
    Text,
}

fn font(ink: Ink) -> pango::FontDescription {
    let family = if matches!(ink, Ink::Name | Ink::Code) { MONO } else { SANS };
    let mut font = pango::FontDescription::new();
    font.set_family(family);
    font.set_absolute_size(size(ink) * f64::from(pango::SCALE));
    if ink == Ink::Name {
        font.set_weight(pango::Weight::Bold);
    }
    font
}

fn size(ink: Ink) -> f64 {
    match ink {
        Ink::Kind | Ink::Code => 11.5,
        Ink::Name => 13.0,
        Ink::Detail | Ink::Text => 12.5,
    }
}

/// How long a text is where it will be read.
pub trait Measure {
    fn width(&self, text: &str, ink: Ink) -> f64;
}

fn layout(context: &pango::Context, text: &str, ink: Ink) -> pango::Layout {
    let layout = pango::Layout::new(context);
    layout.set_font_description(Some(&font(ink)));
    layout.set_text(text);
    layout
}

impl Measure for pango::Context {
    fn width(&self, text: &str, ink: Ink) -> f64 {
        f64::from(layout(self, text, ink).pixel_size().0)
    }
}

/// For a drawing that another device shows with letters of its own.
struct Guess;

impl Measure for Guess {
    fn width(&self, text: &str, ink: Ink) -> f64 {
        let each = if matches!(ink, Ink::Name | Ink::Code) { 0.61 } else { 0.56 };
        text.chars().count() as f64 * each * size(ink)
    }
}

/// Where a drawing goes: the screen, paper or a file. Everything has one color; `strength` is how
/// much of it.
trait Surface {
    fn line(&mut self, points: &[Point], dashed: bool, strength: f32);
    fn fill(&mut self, points: &[Point], strength: f32);
    fn frame(&mut self, r: &Rect, radius: f32);
    /// `y` is the top of the letters; `x`, their middle or their start.
    fn text(&mut self, text: &str, ink: Ink, x: f64, y: f64, centered: bool, strength: f32);
}

struct Screen<'a> {
    context: &'a pango::Context,
    snap: &'a gtk::Snapshot,
    color: &'a gdk::RGBA,
}

impl Surface for Screen<'_> {
    fn line(&mut self, points: &[Point], dashed: bool, strength: f32) {
        let path = gsk::PathBuilder::new();
        for (i, p) in points.iter().enumerate() {
            if i == 0 { path.move_to(p.0 as f32, p.1 as f32) } else { path.line_to(p.0 as f32, p.1 as f32) }
        }
        let line = gsk::Stroke::new(1.3);
        if dashed {
            line.set_dash(&[5.0, 4.0]);
        }
        self.snap.append_stroke(&path.to_path(), &line, &alpha(self.color, strength));
    }

    fn fill(&mut self, points: &[Point], strength: f32) {
        let path = gsk::PathBuilder::new();
        path.move_to(points[0].0 as f32, points[0].1 as f32);
        for p in &points[1..] {
            path.line_to(p.0 as f32, p.1 as f32);
        }
        path.close();
        self.snap.append_fill(&path.to_path(), gsk::FillRule::Winding, &alpha(self.color, strength));
    }

    fn frame(&mut self, r: &Rect, radius: f32) {
        let rect = graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32);
        let round = gsk::RoundedRect::from_rect(rect, radius);
        let path = gsk::PathBuilder::new();
        path.add_rounded_rect(&round);
        self.snap.append_fill(&path.to_path(), gsk::FillRule::Winding, &alpha(self.color, 0.05));
        self.snap.append_border(&round, &[1.0; 4], &[alpha(self.color, 0.45); 4]);
    }

    fn text(&mut self, text: &str, ink: Ink, x: f64, y: f64, centered: bool, strength: f32) {
        let layout = layout(self.context, text, ink);
        let x = if centered { x - f64::from(layout.pixel_size().0) / 2.0 } else { x };
        self.snap.save();
        self.snap.translate(&point((x, y)));
        self.snap.append_layout(&layout, &alpha(self.color, strength));
        self.snap.restore();
    }
}

/// A picture that stands on its own, for the phone. It takes the light or dark color by itself.
struct Svg(String);

impl Svg {
    fn path(points: &[Point]) -> String {
        points.iter().map(|(x, y)| format!("{x:.1},{y:.1}")).collect::<Vec<_>>().join(" ")
    }
}

impl Surface for Svg {
    fn line(&mut self, points: &[Point], dashed: bool, strength: f32) {
        let dash = if dashed { " stroke-dasharray=\"5 4\"" } else { "" };
        self.0 += &format!("<polyline class=\"l\" points=\"{}\" opacity=\"{strength}\"{dash}/>", Self::path(points));
    }

    fn fill(&mut self, points: &[Point], strength: f32) {
        self.0 += &format!("<polygon points=\"{}\" opacity=\"{strength}\"/>", Self::path(points));
    }

    fn frame(&mut self, r: &Rect, radius: f32) {
        self.0 += &format!("<rect class=\"b\" x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"{radius}\"/>", r.x, r.y, r.w, r.h);
    }

    fn text(&mut self, text: &str, ink: Ink, x: f64, y: f64, centered: bool, strength: f32) {
        let mono = if matches!(ink, Ink::Name | Ink::Code) { " m" } else { "" };
        let (bold, middle) = (if ink == Ink::Name { " n" } else { "" }, if centered { " c" } else { "" });
        self.0 += &format!(
            "<text class=\"t{mono}{bold}{middle}\" x=\"{x:.1}\" y=\"{:.1}\" font-size=\"{}\" opacity=\"{strength}\">{}</text>",
            y + size(ink) * 1.05, size(ink), gtk::glib::markup_escape_text(text),
        );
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

fn card(node: &Node, rounded: bool, pen: &dyn Measure) -> Card {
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

#[derive(Clone, Copy)]
enum Tip {
    Open,
    Full,
    Triangle,
    Diamond,
}

/// The mark at `to` of a line that arrives from `from`.
fn tip(on: &mut dyn Surface, from: Point, to: Point, tip: Tip) {
    let length = (to.0 - from.0).hypot(to.1 - from.1).max(0.01);
    let (ux, uy) = ((to.0 - from.0) / length, (to.1 - from.1) / length);
    let at = |back: f64, aside: f64| (to.0 - ux * back - uy * aside, to.1 - uy * back + ux * aside);
    let points = match tip {
        Tip::Open => return on.line(&[at(8.0, 4.0), to, at(8.0, -4.0)], false, SOFT),
        Tip::Full => vec![to, at(8.0, 4.0), at(8.0, -4.0)],
        Tip::Triangle => vec![to, at(11.0, 6.0), at(11.0, -6.0)],
        Tip::Diamond => vec![to, at(6.0, 4.0), at(12.0, 0.0), at(6.0, -4.0)],
    };
    on.fill(&points, SOFT);
}

const SOFT: f32 = 0.7;
const MUTED: f32 = 0.72;
const FAINT: f32 = 0.25;

type Paint = Box<dyn Fn(&mut dyn Surface)>;

/// A drawing of `width` × `height` units, for the screen and for paper.
pub struct Sketch {
    pub width: f64,
    pub height: f64,
    name: String,
    paint: Paint,
}

impl Sketch {
    pub fn scale(&self, width: f64, height: f64) -> f64 {
        (width / self.width).min(height / self.height)
    }

    pub fn paint(&self, context: &pango::Context, snap: &gtk::Snapshot, color: &gdk::RGBA) {
        (self.paint)(&mut Screen { context, snap, color });
    }

    fn svg(&self) -> String {
        let mut svg = Svg(format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{0:.0}\" height=\"{1:.0}\" viewBox=\"0 0 {0:.0} {1:.0}\"><style>\
             svg{{color:#111;fill:currentColor;font-family:sans-serif}}@media(prefers-color-scheme:dark){{svg{{color:#ececec}}}}\
             .l{{fill:none;stroke:currentColor;stroke-width:1.3}}.b{{fill-opacity:.05;stroke:currentColor;stroke-opacity:.45}}\
             .m{{font-family:monospace}}.n{{font-weight:700}}.c{{text-anchor:middle}}</style>",
            self.width.ceil(), self.height.ceil(),
        ));
        (self.paint)(&mut svg);
        svg.0 + "</svg>"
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
        paint(&mut Screen { context: &me.pango_context(), snap, color: &me.color() });
        snap.restore();
    });
    view.set_size_request((width * SMALLEST) as i32, (height * SMALLEST) as i32);
    view.set_hexpand(true);
    view.set_vexpand(true);
    view.update_property(&[gtk::accessible::Property::Label(name)]);
    view
}

/// `states`: rounded boxes, without their kind.
pub fn graph(pen: &dyn Measure, data: &Graph, states: bool, room: (f64, f64)) -> Sketch {
    let cards: Vec<Card> = data.nodes.iter().map(|n| card(n, states, pen)).collect();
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
    let paint = Box::new(move |on: &mut dyn Surface| paint(on, &drawing, &cards, &edges));
    Sketch { width, height, name, paint }
}

fn paint(on: &mut dyn Surface, d: &Drawing, cards: &[Card], edges: &[(EdgeKind, String)]) {
    for (points, (kind, _)) in d.lines.iter().zip(edges) {
        let [first, second, ..] = points[..] else { continue };
        let last = points.len() - 1;
        on.line(points, matches!(kind, EdgeKind::Uses | EdgeKind::Inherits), SOFT);
        match kind {
            EdgeKind::Contains => tip(on, second, first, Tip::Diamond),
            EdgeKind::Inherits => tip(on, points[last - 1], points[last], Tip::Triangle),
            EdgeKind::References => {}
            _ => tip(on, points[last - 1], points[last], Tip::Open),
        }
    }
    for (at, (_, text)) in d.labels.iter().zip(edges) {
        if let Some((x, y)) = at {
            on.text(text, Ink::Text, *x, y - 13.0, true, 1.0);
        }
    }
    for (r, card) in d.boxes.iter().zip(cards) {
        on.frame(r, if card.rounded { 14.0 } else { 4.0 });
        // A box made taller for its lines keeps its text in the middle, unless it has compartments.
        let down = if card.rules.is_empty() { (r.h - card.height) / 2.0 } else { 0.0 };
        for (text, ink, y, centered) in &card.lines {
            let x = if *centered { r.x + r.w / 2.0 } else { r.x + 12.0 };
            on.text(text, *ink, x, r.y + y + down, *centered, if matches!(ink, Ink::Name | Ink::Code) { 1.0 } else { MUTED });
        }
        for y in &card.rules {
            on.line(&[(r.x, r.y + y), (r.x + r.w, r.y + y)], false, FAINT);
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

pub fn sequence(pen: &dyn Measure, data: &Sequence) -> Sketch {
    const EDGE: f64 = 100.0;
    const ROW: f64 = 32.0;
    enum Row {
        Section(String),
        Message { from: f64, to: f64, text: String, long: f64, reply: bool },
    }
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
        Step::Message(m) => Row::Message { from: column(&m.from), to: column(&m.to), text: m.text.clone(), long: pen.width(&m.text, Ink::Text), reply: m.reply },
    }).collect();
    let height = 78.0 + ROW * rows.len() as f64;
    let heads: Vec<(f64, String)> = data.participants.iter().map(|p| (column(p), p.clone())).collect();
    let name = format!("{}: {}", data.title, data.participants.join(", "));
    let paint = Box::new(move |on: &mut dyn Surface| {
        for (x, text) in &heads {
            on.line(&[(*x, 40.0), (*x, height - 8.0)], true, FAINT);
            on.frame(&Rect { x: x - 88.0, y: 6.0, w: 176.0, h: 34.0 }, 4.0);
            on.text(text, Ink::Name, *x, 14.0, true, 1.0);
        }
        for (i, row) in rows.iter().enumerate() {
            let y = 78.0 + ROW * i as f64;
            match row {
                Row::Section(text) => {
                    on.line(&[(10.0, y - 14.0), (wide - 10.0, y - 14.0)], false, FAINT);
                    on.text(text, Ink::Code, 14.0, y - 10.0, false, SOFT);
                }
                Row::Message { from, to, text, long, reply } => {
                    if from == to {
                        // The last participant has no room to its right.
                        let way = if from + 42.0 + long > wide { -1.0 } else { 1.0 };
                        on.line(&[(*from, y - 7.0), (from + way * 34.0, y - 7.0), (from + way * 34.0, y + 6.0), (*from, y + 6.0)], false, SOFT);
                        tip(on, (from + way * 34.0, y + 6.0), (*from, y + 6.0), Tip::Full);
                        on.text(text, Ink::Text, if way > 0.0 { from + 42.0 } else { from - 42.0 - long }, y - 9.0, false, 1.0);
                    } else {
                        on.line(&[(*from, y), (*to, y)], *reply, SOFT);
                        tip(on, (*from, y), (*to, y), if *reply { Tip::Open } else { Tip::Full });
                        on.text(text, Ink::Text, (from + to) / 2.0, y - 18.0, true, 1.0);
                    }
                }
            }
        }
    });
    Sketch { width: wide, height, name, paint }
}

/// The graphs and sequences of a report as pictures for a phone, taller than wide.
pub fn graph_svg(data: &Graph, states: bool) -> String {
    graph(&Guess, data, states, (460.0, 760.0)).svg()
}

pub fn sequence_svg(data: &Sequence) -> String {
    sequence(&Guess, data).svg()
}

#[cfg(test)]
mod tests {
    use super::{columns, graph_svg};

    #[test]
    fn a_picture_for_the_phone_has_every_text_escaped_and_nothing_that_runs() {
        let cite = |text: &str| serde_json::json!({"file": "a.rs", "text": text});
        let graph = serde_json::from_value(serde_json::json!({"title": "G", "nodes": [
            {"id": "a", "name": "<script>x</script>", "attributes": ["a & b"], "cite": cite("aaaa")},
            {"id": "b", "name": "B", "cite": cite("bbbb")},
        ], "edges": [{"from": "a", "to": "b", "kind": "calls", "text": "\"pide\""}]})).unwrap();
        let svg = graph_svg(&graph, false);
        assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>"));
        assert!(svg.contains("&lt;script&gt;") && svg.contains("a &amp; b") && !svg.contains("<script"));
        assert_eq!(svg.matches("<rect ").count(), 2);
    }

    #[test]
    fn a_long_text_widens_only_its_columns() {
        assert_eq!(columns(4, vec![(0, 2, 300.0), (2, 3, 310.0)]), [0.0, 190.0, 380.0, 690.0]);
        assert_eq!(columns(3, vec![(0, 2, 500.0), (0, 1, 210.0)]), [0.0, 260.0, 500.0]);
        assert_eq!(columns(1, vec![(0, 0, 900.0)]), [0.0]);
    }
}
