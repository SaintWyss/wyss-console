//! The map on the screen: draws a scene, and moves and zooms over it.
use crate::i18n::{tr, trf};
use crate::theme;
use crate::view::TermView;
use gtk::{gdk, glib, graphene, gsk, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wyss_console::project::map::scene::{Changed, Key, Kind, Line, Mark, Path, Point, Rect, Scene, Step, Title, Tone};
use wyss_console::project::map::{GroupKind, Map, Zone};

const SANS: &str = "IBM Plex Sans, Inter, Segoe UI, sans-serif";
/// What the bar over the map takes, and the air on the other sides.
const TOP: f64 = 58.0;
const AIR: f64 = 18.0;
/// What the buttons under it take.
const LOW: f64 = 54.0;
const CLOSEST: f64 = 2.5;
const FARTHEST: f64 = 0.12;
const MOVE: f64 = 260_000.0;
/// Below this the names are drawn bigger, and alone.
const FAR: f64 = 0.75;

pub fn group_name(map: &Map, group: usize) -> String {
    let group = &map.groups[group];
    match group.kind {
        GroupKind::Feature => { let mut c = group.name.chars(); c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default() }
        GroupKind::Shared => group.name.clone(),
        GroupKind::Documents => tr("Documents"),
        GroupKind::Tests => tr("Tests"),
        GroupKind::Root => tr("Root"),
    }
}

pub fn layer_name(layer: u8) -> String {
    tr(match layer {
        0 => crate::t!("Screen"),
        1 => crate::t!("Entry"),
        2 => crate::t!("Application"),
        3 => crate::t!("Domain"),
        _ => crate::t!("Data"),
    })
}

fn zone_name(zone: Zone) -> String {
    tr(match zone {
        Zone::Web => crate::t!("Web"),
        Zone::Server => crate::t!("Server"),
        Zone::Aside => crate::t!("Outside the program"),
    })
}

pub fn files_count(count: usize) -> String {
    if count == 1 { tr("1 file") } else { trf("{count} files", &[("count", &count.to_string())]) }
}

struct Inks {
    text: gdk::RGBA,
    muted: gdk::RGBA,
    bg: gdk::RGBA,
    surface: gdk::RGBA,
    accent: gdk::RGBA,
    on_accent: gdk::RGBA,
    warn: gdk::RGBA,
    ok: gdk::RGBA,
    related: gdk::RGBA,
}

impl Inks {
    fn now() -> Self {
        let ink = |name: &str| gdk::RGBA::parse(theme::token(theme::current(), name).expect("a token")).expect("a color");
        Self {
            text: ink("text"), muted: ink("muted"), bg: ink("bg"), surface: ink("surface-control"), accent: ink("accent"), on_accent: ink("text-on-accent"),
            warn: ink("warn"), ok: ink("ok"), related: gdk::RGBA::parse(crate::palette::related(theme::current())).expect("a color"),
        }
    }
}

fn faded(color: &gdk::RGBA, alpha: f32) -> gdk::RGBA {
    color.with_alpha(color.alpha() * alpha)
}

fn rounded(r: &Rect, radius: f32) -> gsk::RoundedRect {
    gsk::RoundedRect::from_rect(graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32), radius)
}

struct Pen<'a> {
    context: &'a pango::Context,
    snap: &'a gtk::Snapshot,
    inks: &'a Inks,
    /// How far it is looked at from.
    zoom: f64,
}

#[derive(Clone, Copy)]
enum At {
    Left,
    Middle,
}

impl Pen<'_> {
    fn layout(&self, text: &str, size: f64, bold: bool) -> pango::Layout {
        let mut font = pango::FontDescription::new();
        font.set_family(SANS);
        font.set_absolute_size(size * f64::from(pango::SCALE));
        if bold { font.set_weight(pango::Weight::Semibold) }
        let layout = pango::Layout::new(self.context);
        layout.set_font_description(Some(&font));
        layout.set_text(text);
        layout
    }

    fn put(&self, layout: &pango::Layout, r: &Rect, at: At, color: &gdk::RGBA) {
        if layout.pixel_size().0 as f64 > r.w {
            layout.set_width((r.w * f64::from(pango::SCALE)) as i32);
            layout.set_ellipsize(pango::EllipsizeMode::End);
        }
        let (w, h) = layout.pixel_size();
        let x = match at { At::Left => r.x, At::Middle => r.x + (r.w - w as f64) / 2.0 };
        self.snap.save();
        self.snap.translate(&graphene::Point::new(x as f32, (r.y + (r.h - h as f64) / 2.0) as f32));
        self.snap.append_layout(layout, color);
        self.snap.restore();
    }

    fn text(&self, text: &str, r: &Rect, size: f64, bold: bool, at: At, color: &gdk::RGBA) {
        self.put(&self.layout(text, size, bold), r, at, color);
    }

    /// A name that is still read from far. All of them grow the same: a bigger one would look more important.
    fn name(&self, text: &str, r: &Rect, size: f64, color: &gdk::RGBA) {
        let mut big = if self.zoom < FAR { (11.0 / self.zoom).clamp(size, size * 1.18) } else { size };
        let mut layout = self.layout(text, big, true);
        let wide = layout.pixel_size().0 as f64;
        if wide > r.w && big > size {
            big = (big * r.w / wide).max(size);
            layout = self.layout(text, big, true);
        }
        self.put(&layout, r, At::Middle, color);
    }

    fn fill(&self, r: &Rect, radius: f32, color: &gdk::RGBA) {
        self.snap.push_rounded_clip(&rounded(r, radius));
        self.snap.append_color(color, &graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32));
        self.snap.pop();
    }

    fn border(&self, r: &Rect, radius: f32, wide: f32, color: &gdk::RGBA) {
        self.snap.append_border(&rounded(r, radius), &[wide; 4], &[*color; 4]);
    }

    fn line(&self, line: &Line) {
        let (color, wide) = match line.tone {
            Tone::Plain => (faded(&self.inks.muted, if line.dim { 0.13 } else { 0.75 }), 1.3),
            Tone::Faint => (faded(&self.inks.related, 0.22), 1.1),
            Tone::Side => (faded(&self.inks.muted, 0.7), 1.1),
            Tone::Related => (self.inks.related, 1.7),
            Tone::Main => (self.inks.accent, 2.0),
        };
        let b = gsk::PathBuilder::new();
        let p = |p: Point| graphene::Point::new(p.0 as f32, p.1 as f32);
        b.move_to(line.path.start.0 as f32, line.path.start.1 as f32);
        for step in &line.path.steps {
            match step {
                Step::Line(to) => b.line_to(to.0 as f32, to.1 as f32),
                Step::Curve(a, c, to) => b.cubic_to(p(*a).x(), p(*a).y(), p(*c).x(), p(*c).y(), p(*to).x(), p(*to).y()),
            }
        }
        let ((x, y), (dx, dy)) = tip(&line.path, line.back);
        let (long, wide_tip) = (7.0, 4.0);
        b.move_to((x - dx * long - dy * wide_tip) as f32, (y - dy * long + dx * wide_tip) as f32);
        b.line_to(x as f32, y as f32);
        b.line_to((x - dx * long + dy * wide_tip) as f32, (y - dy * long - dx * wide_tip) as f32);
        // From far a line of its own width would be lost.
        let stroke = gsk::Stroke::new((wide / self.zoom.clamp(0.4, 1.0)) as f32);
        stroke.set_line_cap(gsk::LineCap::Round);
        stroke.set_line_join(gsk::LineJoin::Round);
        self.snap.append_stroke(&b.to_path(), &stroke, &color);
    }

    fn scene(&self, map: &Map, scene: &Scene, chosen: Option<usize>, layers: u8, hover: Option<Key>) {
        let i = self.inks;
        for (zone, r) in &scene.zones {
            self.fill(r, 14.0, &faded(if *zone == Zone::Server { &i.accent } else { &i.text }, 0.035));
            self.border(r, 14.0, 1.0, &faded(&i.text, 0.10));
        }
        for h in &scene.headings {
            let (text, at, size) = match h.title {
                Title::Zone(zone) => (zone_name(zone), At::Left, 17.0),
                Title::Layer(layer) => (layer_name(layer), At::Middle, 14.0),
                Title::Shared => (tr("Shared"), At::Middle, 14.0),
            };
            let size = if self.zoom < FAR { (size * FAR / self.zoom).min(24.0) } else { size };
            self.text(&text, &h.rect, size, true, at, if h.on { &i.text } else { &i.muted });
        }
        // What is open is under the lines that go into it.
        for item in &scene.items {
            let Kind::Open(columns) = &item.kind else { continue };
            let r = &item.rect;
            self.fill(r, 12.0, &i.bg);
            for (layer, x, w) in columns {
                let column = Rect { x: *x - 6.0, y: r.y + 30.0, w: *w - 14.0, h: r.h - 38.0 };
                if layers & (1 << layer) != 0 { self.fill(&column, 8.0, &faded(&i.accent, 0.08)) }
                self.text(&layer_name(*layer), &Rect { x: *x, y: r.y + 35.0, w: *w, h: 20.0 }, 13.0, true, At::Left, &i.muted);
            }
            self.border(r, 12.0, 1.0, &faded(&i.text, 0.5));
            let Key::Node(_, group) = item.key else { continue };
            self.text(&group_name(map, group), &Rect { x: r.x + 14.0, y: r.y + 8.0, w: r.w - 56.0, h: 24.0 }, 17.0, true, At::Left, &i.text);
            let x = close(r);
            if hover == Some(item.key) { self.fill(&x, 6.0, &faded(&i.text, 0.10)) }
            let b = gsk::PathBuilder::new();
            let (cx, cy) = ((x.x + x.w / 2.0) as f32, (x.y + x.h / 2.0) as f32);
            for d in [1.0, -1.0] {
                b.move_to(cx - 4.5, cy - 4.5 * d);
                b.line_to(cx + 4.5, cy + 4.5 * d);
            }
            self.snap.append_stroke(&b.to_path(), &gsk::Stroke::new(1.5), &i.muted);
        }
        for line in &scene.lines { self.line(line) }
        for item in &scene.items {
            let r = &item.rect;
            if matches!(item.kind, Kind::Open(_)) { continue }
            // Something dark on a line would show the line through.
            self.fill(r, 6.0, &i.bg);
            self.snap.push_opacity(if item.off { 0.28 } else if item.mark == Mark::Dim { 0.3 } else { 1.0 });
            self.fill(r, 6.0, &i.surface);
            match item.mark {
                Mark::Own => self.fill(r, 6.0, &faded(&i.accent, 0.25)),
                Mark::Related => self.fill(r, 6.0, &faded(&i.related, 0.17)),
                _ if hover == Some(item.key) => self.fill(r, 6.0, &faded(&i.text, 0.08)),
                _ => {}
            }
            let edge = match (item.mark, item.changed) {
                (Mark::Own, _) => i.accent,
                (Mark::Related, _) => i.related,
                (_, Some(Changed::New)) => i.ok,
                (_, Some(Changed::Edited)) => i.warn,
                (Mark::Lit, _) => faded(&i.text, 0.7),
                _ => faded(&i.text, 0.32),
            };
            self.border(r, 6.0, if item.mark == Mark::Own { 1.8 } else { 1.1 }, &edge);
            let room = Rect { x: r.x + 5.0, w: r.w - 10.0, ..*r };
            match &item.kind {
                Kind::Node => {
                    let (Key::Node(_, group) | Key::Slot(_, group)) = item.key else { unreachable!("a node") };
                    let name = group_name(map, group);
                    if self.zoom < FAR {
                        self.name(&name, &room, 14.0, &i.text);
                    } else {
                        self.name(&name, &Rect { y: r.y + 6.0, h: 20.0, ..room }, 14.0, &i.text);
                        self.text(&files_count(item.count), &Rect { y: r.y + 26.0, h: 17.0, ..room }, 12.0, false, At::Middle, &i.muted);
                    }
                }
                Kind::Cell => self.name(&topic(map, item.files[0], item.count), &room, 13.0, &i.text),
                Kind::File => self.text(map.files[item.files[0]].name(), &room, 12.5, false, At::Left, &i.text),
                Kind::Files(inner) => {
                    self.text(&topic(map, item.files[0], 1), &Rect { y: r.y + 3.0, h: 24.0, ..room }, 13.0, true, At::Left, &i.text);
                    for f in inner {
                        let on = chosen == Some(f.file);
                        let (back, ink) = if on { (i.accent, i.on_accent) } else {
                            (faded(&i.text, if hover == Some(Key::File(f.file)) { 0.14 } else if f.lit { 0.07 } else { 0.0 }), faded(&i.text, if f.lit { 1.0 } else { 0.6 }))
                        };
                        self.fill(&Rect { h: f.rect.h - 1.0, ..f.rect }, 4.0, &back);
                        let dot = map.files[f.file].change.map_or(faded(&ink, 0.3), |c| if on { ink } else if c.new { i.ok } else { i.warn });
                        self.fill(&Rect { x: f.rect.x + 6.0, y: f.rect.y + 7.0, w: 6.0, h: 6.0 }, 2.0, &dot);
                        self.text(map.files[f.file].name(), &Rect { x: f.rect.x + 18.0, w: f.rect.w - 22.0, ..f.rect }, 12.0, false, At::Left, &ink);
                    }
                }
                Kind::Open(_) => {}
            }
            self.snap.pop();
        }
    }
}

fn topic(map: &Map, file: usize, count: usize) -> String {
    let name = Some(map.files[file].topic.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| tr("General"));
    if count > 1 { format!("{name} {count}") } else { name }
}

/// Where the button that closes an open group is.
fn close(r: &Rect) -> Rect {
    Rect { x: r.x + r.w - 38.0, y: r.y + 5.0, w: 30.0, h: 28.0 }
}

/// The point of the arrow of a line, and where it looks.
fn tip(path: &Path, back: bool) -> (Point, Point) {
    let (at, from) = if back {
        let next = match path.steps.first() { Some(Step::Line(p)) => *p, Some(Step::Curve(a, _, _)) => *a, None => path.start };
        (path.start, next)
    } else {
        let before = match path.steps.last() {
            Some(Step::Curve(_, b, _)) => *b,
            _ => match path.steps.iter().rev().nth(1) { Some(Step::Line(p) | Step::Curve(_, _, p)) => *p, None => path.start },
        };
        (path.end(), before)
    };
    let (dx, dy) = (at.0 - from.0, at.1 - from.1);
    let long = dx.hypot(dy).max(0.001);
    (at, (dx / long, dy / long))
}

/// The world is drawn at `x + k · place`.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Camera {
    k: f64,
    x: f64,
    y: f64,
}

impl Camera {
    fn over(r: &Rect, (w, h): (f64, f64)) -> Self {
        let k = ((w - 2.0 * AIR) / r.w.max(1.0)).min((h - TOP - LOW) / r.h.max(1.0)).clamp(FARTHEST, 1.15);
        Self { k, x: (w - r.w * k) / 2.0 - r.x * k, y: TOP + (h - TOP - LOW - r.h * k) / 2.0 - r.y * k }
    }

    fn zoomed(self, by: f64, (px, py): Point) -> Self {
        let k = (self.k * by).clamp(FARTHEST, CLOSEST);
        let by = k / self.k;
        Self { k, x: px - (px - self.x) * by, y: py - (py - self.y) * by }
    }

    fn world(self, (x, y): Point) -> Point {
        ((x - self.x) / self.k, (y - self.y) / self.k)
    }
}

/// What a click was on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    Key(Key),
    Close,
    Nothing,
}

#[derive(Default)]
struct Shown {
    map: Rc<Map>,
    scene: Scene,
    chosen: Option<usize>,
    layers: u8,
}

pub struct Canvas {
    pub view: TermView,
    shown: RefCell<Shown>,
    camera: Cell<Camera>,
    /// What to keep in view until somebody moves the map.
    target: Cell<Option<Rect>>,
    hover: Cell<Option<Key>>,
    /// The drawing, with how far it was made for.
    drawn: RefCell<Option<(i32, gsk::RenderNode)>>,
    moving: RefCell<Option<gtk::TickCallbackId>>,
}

impl Canvas {
    pub fn new(click: impl Fn(Hit, i32) + 'static) -> Rc<Self> {
        let canvas = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let (draw, resize) = (weak.clone(), weak.clone());
            Self {
                view: TermView::new(
                    Box::new(move |snap, w, h| if let Some(c) = draw.upgrade() { c.draw(snap, w, h) }),
                    Box::new(move |_, _| if let Some(c) = resize.upgrade() { c.settle() }),
                ),
                shown: RefCell::default(),
                camera: Cell::new(Camera { k: 1.0, x: 0.0, y: 0.0 }),
                target: Cell::new(None),
                hover: Cell::new(None),
                drawn: RefCell::default(),
                moving: RefCell::default(),
            }
        });
        canvas.view.set_overflow(gtk::Overflow::Hidden);
        canvas.view.add_css_class("explorer-map");
        canvas.listen(click);
        canvas
    }

    fn listen(self: &Rc<Self>, click: impl Fn(Hit, i32) + 'static) {
        let drag = gtk::GestureDrag::new();
        let from = Rc::new(Cell::new((0.0, 0.0)));
        drag.connect_drag_begin({
            let (c, from) = (Rc::downgrade(self), from.clone());
            move |_, _, _| if let Some(c) = c.upgrade() { c.still(); from.set((c.camera.get().x, c.camera.get().y)) }
        });
        drag.connect_drag_update({
            let c = Rc::downgrade(self);
            move |g, dx, dy| {
                let Some(c) = c.upgrade() else { return };
                if dx.hypot(dy) < 6.0 && g.current_event_state().is_empty() { return }
                g.set_state(gtk::EventSequenceState::Claimed);
                c.view.set_cursor_from_name(Some("grabbing"));
                c.look(Camera { x: from.get().0 + dx, y: from.get().1 + dy, ..c.camera.get() });
            }
        });
        drag.connect_drag_end({
            let c = Rc::downgrade(self);
            move |_, _, _| if let Some(c) = c.upgrade() { c.view.set_cursor_from_name(None) }
        });
        let press = gtk::GestureClick::new();
        press.connect_released({
            let c = Rc::downgrade(self);
            move |_, times, x, y| if let Some(c) = c.upgrade() { c.view.grab_focus(); click(c.hit((x, y)), times) }
        });
        let pointer = Rc::new(Cell::new((0.0, 0.0)));
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion({
            let (c, pointer) = (Rc::downgrade(self), pointer.clone());
            move |_, x, y| {
                pointer.set((x, y));
                if let Some(c) = c.upgrade() { c.point(Some((x, y))) }
            }
        });
        motion.connect_leave({
            let c = Rc::downgrade(self);
            move |_| if let Some(c) = c.upgrade() { c.point(None) }
        });
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        wheel.connect_scroll({
            let (c, pointer) = (Rc::downgrade(self), pointer.clone());
            move |w, dx, dy| {
                let Some(c) = c.upgrade() else { return glib::Propagation::Proceed };
                c.still();
                let now = c.camera.get();
                // Two fingers on a touchpad move the map; a wheel comes closer, as in any map.
                let pad = w.unit() == gdk::ScrollUnit::Surface && !w.current_event_state().contains(gdk::ModifierType::CONTROL_MASK);
                c.look(if pad { Camera { x: now.x - dx, y: now.y - dy, ..now } } else {
                    now.zoomed((-dy * if w.unit() == gdk::ScrollUnit::Surface { 0.01 } else { 0.16 }).exp(), pointer.get())
                });
                glib::Propagation::Stop
            }
        });
        let pinch = gtk::GestureZoom::new();
        let start = Rc::new(Cell::new(self.camera.get()));
        pinch.connect_begin({
            let (c, start) = (Rc::downgrade(self), start.clone());
            move |_, _| if let Some(c) = c.upgrade() { c.still(); start.set(c.camera.get()) }
        });
        pinch.connect_scale_changed({
            let c = Rc::downgrade(self);
            move |g, by| if let (Some(c), Some(at)) = (c.upgrade(), g.bounding_box_center()) { c.look(start.get().zoomed(by, at)) }
        });
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed({
            let c = Rc::downgrade(self);
            move |_, key, _, _| {
                let Some(c) = c.upgrade() else { return glib::Propagation::Proceed };
                let now = c.camera.get();
                let to = |dx: f64, dy: f64| c.look(Camera { x: now.x + dx, y: now.y + dy, ..now });
                match key {
                    gdk::Key::plus | gdk::Key::KP_Add | gdk::Key::equal => c.zoom(1.3),
                    gdk::Key::minus | gdk::Key::KP_Subtract => c.zoom(1.0 / 1.3),
                    gdk::Key::_0 | gdk::Key::Home => c.whole(),
                    gdk::Key::Left => to(60.0, 0.0),
                    gdk::Key::Right => to(-60.0, 0.0),
                    gdk::Key::Up => to(0.0, 60.0),
                    gdk::Key::Down => to(0.0, -60.0),
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        });
        self.view.add_controller(press);
        self.view.add_controller(drag);
        self.view.add_controller(motion);
        self.view.add_controller(wheel);
        self.view.add_controller(pinch);
        self.view.add_controller(keys);
    }

    fn hit(&self, point: Point) -> Hit {
        let shown = self.shown.borrow();
        let at = self.camera.get().world(point);
        if shown.scene.items.iter().any(|i| matches!(i.kind, Kind::Open(_)) && close(&i.rect).has(at)) { return Hit::Close }
        shown.scene.at(at).map_or(Hit::Nothing, Hit::Key)
    }

    fn point(&self, at: Option<Point>) {
        let hit = at.map_or(Hit::Nothing, |p| self.hit(p));
        let shown = self.shown.borrow();
        let open = |k: &Key| shown.scene.items.iter().any(|i| i.key == *k && matches!(i.kind, Kind::Open(_)));
        let over = match hit {
            Hit::Key(key) if !open(&key) => Some(key),
            Hit::Close => at.and_then(|p| shown.scene.at(self.camera.get().world(p))),
            _ => None,
        };
        if self.hover.replace(over) == over { return }
        self.view.set_cursor_from_name(over.map(|_| "pointer"));
        self.view.set_tooltip_text(match over { Some(Key::File(f)) => Some(shown.map.files[f].path.as_str()), _ => None });
        self.redraw();
    }

    pub fn redraw(&self) {
        *self.drawn.borrow_mut() = None;
        self.view.queue_draw();
    }

    /// How wide the name of a group is.
    pub fn width(&self, text: &str) -> f64 {
        let context = self.view.pango_context();
        let pen = Pen { context: &context, snap: &gtk::Snapshot::new(), inks: &Inks::now(), zoom: 1.0 };
        pen.layout(text, 14.0, true).pixel_size().0 as f64
    }

    /// `target`: what to look at; without it the map stays where it is.
    pub fn show(self: &Rc<Self>, map: Rc<Map>, scene: Scene, chosen: Option<usize>, layers: u8, target: Option<Rect>) {
        *self.shown.borrow_mut() = Shown { map, scene, chosen, layers };
        self.hover.set(None);
        self.redraw();
        if target.is_some() { self.aim(target) }
    }

    fn aim(self: &Rc<Self>, target: Option<Rect>) {
        self.still();
        self.target.set(target);
        let (Some(target), Some(size)) = (target, self.size()) else { return };
        let (from, to) = (self.camera.get(), Camera::over(&target, size));
        let calm = !gtk::Settings::default().is_some_and(|s| s.is_gtk_enable_animations());
        if calm || !self.view.is_mapped() || from == to {
            self.camera.set(to);
            return self.view.queue_draw();
        }
        let (c, start) = (Rc::downgrade(self), Cell::new(None));
        let id = self.view.add_tick_callback(move |_, clock| {
            let Some(c) = c.upgrade() else { return glib::ControlFlow::Break };
            let now = clock.frame_time() as f64;
            let begun = start.get().unwrap_or(now);
            start.set(Some(begun));
            let t = ((now - begun) / MOVE).min(1.0);
            let e = 1.0 - (1.0 - t).powi(3);
            let mix = |a: f64, b: f64| a + (b - a) * e;
            c.camera.set(if t < 1.0 { Camera { k: mix(from.k, to.k), x: mix(from.x, to.x), y: mix(from.y, to.y) } } else { to });
            c.view.queue_draw();
            if t < 1.0 { return glib::ControlFlow::Continue }
            // The callback is over: nothing is left to stop.
            c.moving.take();
            glib::ControlFlow::Break
        });
        *self.moving.borrow_mut() = Some(id);
    }

    fn still(&self) {
        if let Some(id) = self.moving.take() { id.remove() }
    }

    fn size(&self) -> Option<(f64, f64)> {
        let (w, h) = (f64::from(self.view.width()), f64::from(self.view.height()));
        (w > 80.0 && h > 80.0).then_some((w, h))
    }

    /// After the window changed.
    fn settle(&self) {
        if self.moving.borrow().is_some() { self.still() }
        if let (Some(target), Some(size)) = (self.target.get(), self.size()) { self.camera.set(Camera::over(&target, size)) }
    }

    /// Moves the map by hand: some of it always stays in view.
    fn look(&self, mut to: Camera) {
        if let Some((w, h)) = self.size() {
            let shown = self.shown.borrow();
            let keep = 80.0;
            to.x = to.x.clamp(keep - shown.scene.w * to.k, w - keep);
            to.y = to.y.clamp(keep - shown.scene.h * to.k, h - keep);
        }
        self.target.set(None);
        self.camera.set(to);
        self.view.queue_draw();
    }

    pub fn zoom(&self, by: f64) {
        self.still();
        if let Some((w, h)) = self.size() { self.look(self.camera.get().zoomed(by, (w / 2.0, h / 2.0))) }
    }

    pub fn whole(self: &Rc<Self>) {
        let all = { let s = self.shown.borrow(); Rect { x: 0.0, y: 0.0, w: s.scene.w, h: s.scene.h } };
        self.aim(Some(all));
    }

    fn draw(&self, snap: &gtk::Snapshot, _: f32, _: f32) {
        let camera = self.camera.get();
        // The sizes change with the distance only when it is far.
        let far = if camera.k < 1.0 { (camera.k * 20.0).round() as i32 } else { 20 };
        let mut drawn = self.drawn.borrow_mut();
        // While it moves the last drawing is good enough.
        if drawn.as_ref().is_none_or(|(k, _)| *k != far && self.moving.borrow().is_none()) {
            let (shown, inks, context, new) = (self.shown.borrow(), Inks::now(), self.view.pango_context(), gtk::Snapshot::new());
            Pen { context: &context, snap: &new, inks: &inks, zoom: (f64::from(far) / 20.0).max(FARTHEST) }.scene(&shown.map, &shown.scene, shown.chosen, shown.layers, self.hover.get());
            *drawn = new.to_node().map(|node| (far, node));
        }
        if let Some((_, node)) = drawn.as_ref() {
            snap.translate(&graphene::Point::new(camera.x as f32, camera.y as f32));
            snap.scale(camera.k as f32, camera.k as f32);
            snap.append_node(node);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_shows_the_whole_target_and_zooms_around_the_pointer() {
        let r = Rect { x: 100.0, y: 50.0, w: 2000.0, h: 900.0 };
        let c = Camera::over(&r, (1000.0, 700.0));
        let (a, b) = (c.world((0.0, TOP)), c.world((1000.0, 700.0)));
        assert!(a.0 <= r.x && a.1 <= r.y && b.0 >= r.x + r.w && b.1 >= r.y + r.h, "{c:?}");
        let near = c.zoomed(1.7, (300.0, 200.0));
        let (p, q) = (c.world((300.0, 200.0)), near.world((300.0, 200.0)));
        assert!((p.0 - q.0).abs() < 1e-6 && (p.1 - q.1).abs() < 1e-6 && near.k > c.k);
    }
}
