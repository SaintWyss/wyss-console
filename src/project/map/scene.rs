//! The drawing of a map for what is chosen: boxes, lines and columns, in units of its own. It knows
//! nothing of the screen: whoever draws it measures the texts.
use super::shape::{Rows, SIDES};
use super::{GroupKind, LAYERS, Map, Relations, Trail, Zone};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub type Point = (f64, f64);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn has(&self, (x, y): Point) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    fn right(&self) -> f64 { self.x + self.w }
    fn bottom(&self) -> f64 { self.y + self.h }
    fn middle(&self) -> Point { (self.x + self.w / 2.0, self.y + self.h / 2.0) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    /// A group on one side.
    Node(Zone, usize),
    /// A feature in one layer, with the layers as columns.
    Slot(u8, usize),
    /// A topic of an open feature, in one layer: the first file of it stands for its name.
    Cell(u8, usize, usize),
    File(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Features,
    Layers,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picked {
    /// A folder, ending in `/`.
    Folder(String),
    Box(Key),
}

/// What is chosen on the map.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub view: View,
    /// The layers to look at, a bit for each one; none is all of them.
    pub layers: u8,
    /// The group shown open in its place.
    pub open: Option<usize>,
    /// A topic of the open feature, by one of its files.
    pub topic: Option<usize>,
    pub file: Option<usize>,
    pub picked: Option<Picked>,
    /// In lowercase.
    pub query: String,
}

impl Choice {
    pub fn close(&mut self) {
        (self.topic, self.file, self.picked) = (None, None, None);
    }

    /// The same choice in a new reading of the project.
    pub fn carry(&self, old: &Map, new: &Map) -> Self {
        let file = |i: usize| new.file(&old.files[i].path);
        let group = |g: usize| new.groups.iter().position(|n| *n == old.groups[g]);
        let key = |key: Key| Some(match key {
            Key::Node(zone, g) => Key::Node(zone, group(g)?),
            Key::Slot(layer, g) => Key::Slot(layer, group(g)?),
            Key::Cell(layer, g, f) => Key::Cell(layer, group(g)?, file(f)?),
            Key::File(f) => Key::File(file(f)?),
        });
        Self {
            open: self.open.and_then(group),
            topic: self.topic.and_then(file),
            file: self.file.and_then(file),
            picked: match &self.picked {
                Some(Picked::Folder(path)) => (!new.inside(path).is_empty()).then(|| Picked::Folder(path.clone())),
                Some(Picked::Box(k)) => key(*k).map(Picked::Box),
                None => None,
            },
            ..self.clone()
        }
    }

    pub fn in_layers(&self, layer: Option<u8>) -> bool {
        self.layers == 0 || layer.is_some_and(|l| self.layers & (1 << l) != 0)
    }

    pub fn toggle(&mut self, layer: u8) {
        self.layers ^= 1 << layer;
        if self.layers == (1 << LAYERS) - 1 { self.layers = 0 }
    }

    /// With one layer, the lines that touch it; with several, the ones between them.
    fn between(&self, map: &Map, a: usize, b: usize) -> bool {
        let (a, b) = (self.in_layers(map.files[a].layer), self.in_layers(map.files[b].layer));
        if self.layers.count_ones() == 1 { a || b } else { a && b }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    None,
    /// Part of what is chosen or of its path.
    Lit,
    /// What is chosen, when it is a folder or a box.
    Own,
    Related,
    /// Something else is chosen.
    Dim,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Changed {
    New,
    Edited,
}

pub struct Inner {
    pub file: usize,
    pub rect: Rect,
    pub lit: bool,
}

pub enum Kind {
    Node,
    /// An open group: where each layer of it starts.
    Open(Vec<(u8, f64, f64)>),
    Cell,
    /// A cell with its files.
    Files(Vec<Inner>),
    File,
}

pub struct Item {
    pub key: Key,
    pub rect: Rect,
    pub kind: Kind,
    pub files: Vec<usize>,
    /// How many of its files are in the chosen layers.
    pub count: usize,
    pub mark: Mark,
    /// Out of the chosen layers.
    pub off: bool,
    pub changed: Option<Changed>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Line(Point),
    Curve(Point, Point, Point),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub start: Point,
    pub steps: Vec<Step>,
}

impl Path {
    fn new(start: Point) -> Self {
        Self { start, steps: Vec::new() }
    }

    pub fn end(&self) -> Point {
        match self.steps.last() { Some(Step::Line(p) | Step::Curve(_, _, p)) => *p, None => self.start }
    }

    fn line(mut self, to: Point) -> Self {
        self.steps.push(Step::Line(to));
        self
    }

    fn curve(mut self, a: Point, b: Point, to: Point) -> Self {
        self.steps.push(Step::Curve(a, b, to));
        self
    }

    /// Down or up to `to`, leaving and arriving straight.
    fn fall(self, to: Point) -> Self {
        let (x, y) = self.end();
        let half = (y + to.1) / 2.0;
        self.curve((x, half), (to.0, half), to)
    }

    fn slide(self, to: Point) -> Self {
        let (x, y) = self.end();
        let half = (x + to.0) / 2.0;
        self.curve((half, y), (half, to.1), to)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tone {
    Plain,
    /// A connection of other topics: there are too many of them to be as strong.
    Faint,
    Side,
    Related,
    Main,
}

pub struct Line {
    pub from: Key,
    pub to: Key,
    pub path: Path,
    pub tone: Tone,
    /// The arrow goes at the start.
    pub back: bool,
    pub dim: bool,
}

pub enum Title {
    Zone(Zone),
    Layer(u8),
    Shared,
}

pub struct Heading {
    pub title: Title,
    pub rect: Rect,
    pub on: bool,
}

#[derive(Default)]
pub struct Scene {
    pub w: f64,
    pub h: f64,
    pub zones: Vec<(Zone, Rect)>,
    pub headings: Vec<Heading>,
    pub items: Vec<Item>,
    pub lines: Vec<Line>,
    pub places: BTreeMap<Key, Rect>,
    pub trail: Option<Trail>,
    pub relations: Option<Relations>,
}

const TALL: f64 = 50.0;
const GAP: f64 = 54.0;
/// Between the two sides.
const GUTTER: f64 = 110.0;
/// Width and gap of a column, and gap of a row, with the layers as columns.
const COLUMN: (f64, f64, f64) = (142.0, 54.0, 44.0);
const FILE: f64 = 21.0;

impl Scene {
    pub fn new(map: &Map, choice: &Choice, width: &dyn Fn(usize) -> f64) -> Self {
        let mut build = Build { map, choice, width, out: Scene::default(), fixed: HashMap::new(), middle: 0.0, lanes: 0, drawn: HashSet::new() };
        build.choose();
        match choice.view {
            View::Features => build.features(),
            View::Layers => build.layers(),
        }
        build.lines();
        build.out
    }

    /// What is under a point, the innermost first.
    pub fn at(&self, point: Point) -> Option<Key> {
        let item = self.items.iter().rev().find(|i| i.rect.has(point))?;
        if let Kind::Files(files) = &item.kind
            && let Some(inner) = files.iter().find(|f| f.rect.has(point))
        {
            return Some(Key::File(inner.file));
        }
        Some(item.key)
    }
}

pub fn topic_files(map: &Map, file: usize) -> Vec<usize> {
    let f = &map.files[file];
    (0..map.files.len()).filter(|i| map.files[*i].group == f.group && map.files[*i].placed() && map.files[*i].topic == f.topic).collect()
}

pub fn key_files(map: &Map, key: Key) -> Vec<usize> {
    match key {
        Key::Node(zone, group) => map.node(zone, group).map(|n| n.files.clone()).unwrap_or_default(),
        Key::Slot(layer, group) => (0..map.files.len()).filter(|i| map.files[*i].group == group && map.files[*i].placed() && map.files[*i].layer == Some(layer)).collect(),
        Key::Cell(layer, _, file) => topic_files(map, file).into_iter().filter(|i| map.files[*i].layer == Some(layer)).collect(),
        Key::File(file) => vec![file],
    }
}

/// A feature opened: its cells, by topic and layer.
struct Opened {
    w: f64,
    h: f64,
    cells: Vec<(Key, Rect, Vec<usize>)>,
    columns: Vec<(u8, f64, f64)>,
}

struct Build<'a> {
    map: &'a Map,
    choice: &'a Choice,
    width: &'a dyn Fn(usize) -> f64,
    out: Scene,
    /// The lines that have their place kept.
    fixed: HashMap<(Key, Key), Path>,
    /// Where the web side ends.
    middle: f64,
    lanes: usize,
    drawn: HashSet<(Key, Key)>,
}

struct Row {
    y: f64,
    h: f64,
    /// Node, x, width, and what it has inside when it is open.
    boxes: Vec<(usize, f64, f64, Option<Opened>)>,
}

impl Build<'_> {
    fn feature(&self, group: usize) -> bool {
        self.map.groups[group].kind == GroupKind::Feature
    }

    /// The box a file is in, as things are shown.
    fn key(&self, file: usize) -> Option<Key> {
        let f = &self.map.files[file];
        if self.choice.view == View::Layers && f.placed() { return Some(Key::Slot(f.layer?, f.group)) }
        let node = Key::Node(f.zone, f.home);
        if self.choice.view == View::Layers || self.choice.open != Some(f.home) { return Some(node) }
        if !self.feature(f.home) { return Some(Key::File(file)) }
        if self.choice.topic.is_some_and(|t| self.map.files[t].topic == f.topic) { return Some(Key::File(file)) }
        Some(self.cell(file))
    }

    fn cell(&self, file: usize) -> Key {
        let f = &self.map.files[file];
        let first = self.map.files.iter().position(|o| o.group == f.group && o.placed() && o.topic == f.topic).unwrap_or(file);
        Key::Cell(f.layer.unwrap_or_default(), f.group, first)
    }

    fn choose(&mut self) {
        // Only what is in a layer is part of a path; the rest has what it uses and who uses it.
        if let Some(file) = self.choice.file.filter(|f| !self.map.files[*f].placed()) {
            self.out.relations = Some(self.map.relations([file].into()));
            return;
        }
        let start = self.choice.file.map(|f| vec![f]).or_else(|| self.choice.topic.map(|t| topic_files(self.map, t)));
        if let Some(start) = start.filter(|s| !s.is_empty()) {
            self.out.trail = Some(self.map.trail(start, self.choice.file.is_none()));
        } else if let Some(picked) = &self.choice.picked {
            let own: BTreeSet<usize> = match picked {
                Picked::Folder(path) => self.map.inside(path).collect(),
                Picked::Box(key) => key_files(self.map, *key).into_iter().collect(),
            };
            self.out.relations = Some(self.map.relations(own));
        }
    }

    fn mark(&self, files: &[usize]) -> Mark {
        if let Some(trail) = &self.out.trail {
            // The screens of other groups are on nearly every path: they would light everything.
            let away = |f: &usize| trail.outside.contains(f) && self.map.files[*f].zone == Zone::Server;
            let lit = files.iter().any(|f| trail.files.contains(f) || away(f));
            return if lit { Mark::Lit } else { Mark::Dim };
        }
        if let Some(r) = &self.out.relations {
            return if files.iter().any(|f| r.own.contains(f)) { Mark::Own }
                else if files.iter().any(|f| r.has(*f)) { Mark::Related }
                else { Mark::Dim };
        }
        if self.choice.query.chars().count() > 1 {
            return if files.iter().any(|f| self.map.files[*f].matches(&self.choice.query)) { Mark::Lit } else { Mark::Dim };
        }
        Mark::None
    }

    fn put(&mut self, key: Key, rect: Rect, kind: Kind, files: Vec<usize>) {
        let inside = files.iter().filter(|f| self.choice.in_layers(self.map.files[**f].layer)).count();
        let changes: Vec<_> = files.iter().filter_map(|f| self.map.files[*f].change).collect();
        let changed = if changes.is_empty() { None } else if changes.iter().all(|c| c.new) { Some(Changed::New) } else { Some(Changed::Edited) };
        let mark = match kind {
            // What is open is looked at: only what it has inside goes dark.
            Kind::Open(_) => Mark::None,
            _ => self.mark(&files),
        };
        self.out.places.insert(key, rect);
        let count = if inside > 0 { inside } else { files.len() };
        self.out.items.push(Item { key, rect, kind, count, mark, off: inside == 0, changed, files });
    }

    fn node_width(&self, node: usize) -> f64 {
        ((self.width)(self.map.nodes[node].group) + 26.0).clamp(96.0, 190.0)
    }

    fn node(&mut self, node: usize, x: f64, y: f64, w: f64) {
        let n = &self.map.nodes[node];
        self.put(Key::Node(n.zone, n.group), Rect { x, y, w, h: TALL }, Kind::Node, n.files.clone());
    }

    fn open(&self, node: usize) -> Opened {
        let n = &self.map.nodes[node];
        if !self.feature(n.group) {
            // Its files, one under the other, in up to four columns.
            let columns = n.files.len().div_ceil(8).clamp(1, 4);
            let tall = n.files.len().div_ceil(columns);
            let cells = n.files.iter().enumerate().map(|(i, f)| {
                (Key::File(*f), Rect { x: 14.0 + (i / tall) as f64 * 190.0, y: 42.0 + (i % tall) as f64 * 25.0, w: 182.0, h: 22.0 }, vec![*f])
            }).collect();
            return Opened { w: 28.0 + columns as f64 * 190.0, h: 52.0 + tall as f64 * 25.0, cells, columns: Vec::new() };
        }
        let placed: Vec<usize> = (0..self.map.files.len()).filter(|f| self.map.files[*f].group == n.group && self.map.files[*f].placed()).collect();
        let mut topics: BTreeMap<&str, BTreeMap<u8, Vec<usize>>> = BTreeMap::new();
        for f in &placed {
            topics.entry(&self.map.files[*f].topic).or_default().entry(self.map.files[*f].layer.unwrap_or_default()).or_default().push(*f);
        }
        // The ones that go through more layers first; the rest of the feature last. Both sides use
        // the same order, so what is on the web is next to its service.
        let mut topics: Vec<_> = topics.into_iter().collect();
        topics.sort_by_key(|(name, layers)| (name.is_empty(), std::cmp::Reverse(layers.len())));
        let web = n.zone == Zone::Web;
        let shown: Vec<u8> = (0..LAYERS).filter(|l| (*l == 0) == web && placed.iter().any(|f| self.map.files[*f].layer == Some(*l))).collect();
        let (w, gap) = (172.0, if web { 0.0 } else { 64.0 });
        let left = |i: usize| 18.0 + i as f64 * (w + gap);
        let (mut cells, mut y) = (Vec::new(), 60.0);
        for (name, layers) in &topics {
            let shown_open = self.choice.topic.is_some_and(|t| self.map.files[t].topic == *name);
            let most = layers.values().map(Vec::len).max().unwrap_or(1) as f64;
            for (i, layer) in shown.iter().enumerate() {
                let Some(files) = layers.get(layer) else { continue };
                let h = if shown_open { 32.0 + files.len() as f64 * FILE } else { 34.0 };
                cells.push((self.cell(files[0]), Rect { x: left(i), y, w: w + if shown_open { 26.0 } else { 0.0 }, h }, files.clone()));
            }
            y += if shown_open { 32.0 + most * FILE } else { 34.0 } + 9.0;
        }
        let count = shown.len() as f64;
        Opened { w: 62.0 + count * w + (count - 1.0) * gap, h: y + 8.0, cells, columns: shown.iter().enumerate().map(|(i, l)| (*l, left(i), w + 26.0)).collect() }
    }

    fn opened(&mut self, node: usize, x: f64, y: f64, inside: Opened) {
        let n = &self.map.nodes[node];
        let columns = inside.columns.iter().map(|(l, at, w)| (*l, x + at, *w)).collect();
        self.put(Key::Node(n.zone, n.group), Rect { x, y, w: inside.w, h: inside.h }, Kind::Open(columns), n.files.clone());
        for (key, r, files) in inside.cells {
            let rect = Rect { x: x + r.x, y: y + r.y, ..r };
            let shown = matches!(key, Key::Cell(..)) && self.choice.topic.is_some_and(|t| self.map.files[t].topic == self.map.files[files[0]].topic);
            let kind = if shown {
                let inner: Vec<Inner> = files.iter().enumerate().map(|(i, f)| Inner {
                    file: *f,
                    rect: Rect { x: rect.x + 4.0, y: rect.y + 27.0 + i as f64 * FILE, w: rect.w - 8.0, h: FILE },
                    lit: self.out.trail.as_ref().is_none_or(|t| t.files.contains(f)),
                }).collect();
                for i in &inner { self.out.places.insert(Key::File(i.file), Rect { x: rect.x, w: rect.w, ..i.rect }); }
                Kind::Files(inner)
            } else if matches!(key, Key::File(_)) { Kind::File } else { Kind::Cell };
            self.put(key, rect, kind, files);
        }
    }

    /// The rows of a side with a group open in its own row, not above `least`.
    fn side_open(&self, side: usize, group: usize, least: f64) -> (Vec<Row>, f64, f64) {
        let mut rows = Vec::new();
        let mut y: f64 = 46.0;
        for row in &self.map.shape.rows[side] {
            let (open, closed): (Vec<usize>, Vec<usize>) = row.iter().partition(|n| self.map.nodes[**n].group == group);
            let parts = closed.chunks(6).len();
            for (i, part) in closed.chunks(6).enumerate() {
                let mut x = 0.0;
                let boxes = part.iter().map(|n| { let w = self.node_width(*n); let at = x; x += w + 22.0; (*n, at, w, None) }).collect();
                rows.push(Row { y, h: TALL, boxes });
                y += TALL + if i + 1 < parts { 14.0 } else { GAP };
            }
            for n in open {
                let inside = self.open(n);
                y = y.max(least);
                let h = inside.h;
                rows.push(Row { y, h, boxes: vec![(n, 0.0, inside.w, Some(inside))] });
                y += h + GAP;
            }
        }
        let wide = rows.iter().filter_map(|r| r.boxes.last().map(|b| b.1 + b.2)).fold(200.0, f64::max);
        (rows, wide + 56.0, y - GAP + 26.0)
    }

    fn features(&mut self) {
        let map = self.map;
        let open = self.choice.open.filter(|g| SIDES.iter().any(|z| map.node(*z, *g).is_some()));
        let some = |side: usize| !map.shape.rows[side].is_empty();
        let mut sides: Vec<(usize, Vec<Row>, f64, f64)> = Vec::new();
        let mut kept: Vec<Option<Rows>> = vec![None, None];
        const TOP: f64 = 104.0;
        if let Some(group) = open {
            // The two halves of a feature start at the same height.
            let mut least = 0.0;
            for _ in 0..4 {
                sides = (0..2).filter(|s| some(*s)).map(|s| { let (r, w, h) = self.side_open(s, group, least); (s, r, w, h) }).collect();
                let top = sides.iter().flat_map(|s| &s.1).filter(|r| r.boxes.iter().any(|b| b.3.is_some())).map(|r| r.y).fold(0.0, f64::max);
                if top == least { break }
                least = top;
            }
        } else {
            for side in (0..2).filter(|s| some(*s)) {
                let placed = Rows::new(&map.shape, side, &|n| self.node_width(n));
                let rows: Vec<Row> = placed.rows.iter().enumerate().map(|(i, row)| Row {
                    y: TOP + i as f64 * (TALL + GAP),
                    h: TALL,
                    boxes: row.iter().filter_map(|s| { let s = &placed.slots[*s]; Some((s.node?, 28.0 + s.x - s.w / 2.0, s.w, None)) }).collect(),
                }).collect();
                let h = TOP + rows.len() as f64 * (TALL + GAP) - GAP + 26.0;
                sides.push((side, rows, placed.width + 56.0, h));
                kept[side] = Some(placed);
            }
        }
        let tall = sides.iter().map(|s| s.3).fold(0.0, f64::max);
        let mut left = 0.0;
        for (side, rows, w, _) in sides {
            self.zone(SIDES[side], Rect { x: left, y: 0.0, w, h: tall });
            for row in rows {
                let wide = row.boxes.last().map_or(0.0, |b| b.1 + b.2);
                let single = row.boxes.first().is_some_and(|b| b.3.is_some());
                // An open feature goes next to its other half; the rest, in the middle.
                let from = if kept[side].is_some() { left } else if !single { left + (w - wide) / 2.0 } else if side == 0 { left + w - wide - 28.0 } else { left + 28.0 };
                debug_assert!(row.h > 0.0);
                for (node, x, w, inside) in row.boxes {
                    match inside {
                        Some(inside) => self.opened(node, from + x, row.y, inside),
                        None => self.node(node, from + x, row.y, w),
                    }
                }
            }
            if let Some(kept) = &kept[side] {
                let y = |slot: usize| TOP + kept.rows.iter().position(|r| r.contains(&slot)).unwrap_or(0) as f64 * (TALL + GAP);
                for ((a, b), through) in &kept.links {
                    let mut path = Path::new((left + 28.0 + kept.end(through[0], through[1], true), y(through[0]) + TALL));
                    for pair in through.windows(2) {
                        path = path.fall((left + 28.0 + kept.end(pair[1], pair[0], false), y(pair[1])));
                        if kept.slots[pair[1]].node.is_none() {
                            let (x, y) = path.end();
                            path = path.line((x, y + TALL));
                        }
                    }
                    let key = |n: usize| Key::Node(map.nodes[n].zone, map.nodes[n].group);
                    self.fixed.insert((key(*a), key(*b)), path);
                }
            }
            if side == 0 { self.middle = left + w }
            left += w + GUTTER;
        }
        (self.out.w, self.out.h) = ((left - GUTTER).max(700.0), tall);
        self.aside();
    }

    fn zone(&mut self, zone: Zone, rect: Rect) {
        self.out.zones.push((zone, rect));
        self.out.headings.push(Heading { title: Title::Zone(zone), rect: Rect { x: rect.x + 18.0, y: rect.y + 10.0, w: rect.w - 36.0, h: 24.0 }, on: false });
    }

    /// What is not part of the program goes below.
    fn aside(&mut self) {
        let nodes: Vec<usize> = (0..self.map.nodes.len()).filter(|n| self.map.nodes[*n].zone == Zone::Aside).collect();
        if nodes.is_empty() { return }
        let top = if self.out.h > 0.0 { self.out.h + 20.0 } else { 0.0 };
        let (mut x, mut y) = (0.0, top + 38.0);
        for n in nodes {
            if self.choice.view == View::Features && self.choice.open == Some(self.map.nodes[n].group) {
                let inside = self.open(n);
                if x > 0.0 { (x, y) = (0.0, y + TALL + 14.0) }
                let h = inside.h;
                self.opened(n, 18.0, y, inside);
                y += h + 14.0;
                continue;
            }
            let w = self.node_width(n);
            if x > 0.0 && x + w > self.out.w - 36.0 { (x, y) = (0.0, y + TALL + 14.0) }
            self.node(n, x + 18.0, y, w);
            x += w + 18.0;
        }
        if x > 0.0 { y += TALL }
        let rect = Rect { x: 0.0, y: top, w: self.out.w, h: y + 20.0 - top };
        self.zone(Zone::Aside, rect);
        self.out.h = y + 22.0;
    }

    fn layers(&mut self) {
        let map = self.map;
        let (w, gap, row) = COLUMN;
        let mut features: Vec<(usize, usize, usize)> = (0..map.groups.len()).filter(|g| self.feature(*g)).map(|g| {
            let files: Vec<_> = map.files.iter().filter(|f| f.group == g).collect();
            (g, files.iter().filter(|f| f.placed()).filter_map(|f| f.layer).collect::<BTreeSet<u8>>().len(), files.len())
        }).filter(|f| f.1 > 0).collect();
        features.sort_by_key(|f| std::cmp::Reverse((f.1, f.2)));
        const TOP: f64 = 82.0;
        let mut low = TOP;
        let mut left = 0.0;
        for zone in SIDES {
            let mut shared: Vec<usize> = (0..map.nodes.len()).filter(|n| map.nodes[*n].zone == zone && !self.feature(map.nodes[*n].group)).collect();
            shared.sort_by_key(|n| std::cmp::Reverse(map.nodes[*n].files.len()));
            // What everybody uses goes on the outer side, in as many columns as it needs.
            let tall = features.len().max(6) * 3 / 2;
            let stacks: Vec<&[usize]> = shared.chunks(tall).collect();
            let layers: Vec<u8> = (0..LAYERS).filter(|l| (*l == 0) == (zone == Zone::Web) && map.files.iter().any(|f| f.placed() && f.layer == Some(*l))).collect();
            let count = stacks.len() + layers.len();
            if count == 0 { continue }
            let x = |i: usize| left + 24.0 + i as f64 * (w + gap);
            let (first_stack, first_layer) = if zone == Zone::Web { (0, stacks.len()) } else { (layers.len(), 0) };
            for (i, layer) in layers.iter().enumerate() {
                let x = x(first_layer + i);
                self.out.headings.push(Heading { title: Title::Layer(*layer), rect: Rect { x, y: 50.0, w, h: 20.0 }, on: self.choice.layers & (1 << layer) != 0 });
                for (r, (group, ..)) in features.iter().enumerate() {
                    let key = Key::Slot(*layer, *group);
                    let files = key_files(map, key);
                    if files.is_empty() { continue }
                    let y = TOP + r as f64 * (TALL + row);
                    self.put(key, Rect { x, y, w, h: TALL }, Kind::Node, files);
                    low = low.max(y + TALL);
                }
            }
            for (i, stack) in stacks.iter().enumerate() {
                let x = x(first_stack + i);
                self.out.headings.push(Heading { title: Title::Shared, rect: Rect { x, y: 50.0, w, h: 20.0 }, on: false });
                for (r, n) in stack.iter().enumerate() {
                    let y = TOP + r as f64 * (TALL + 13.0);
                    self.node(*n, x, y, w);
                    low = low.max(y + TALL);
                }
            }
            let wide = 48.0 + count as f64 * w + (count - 1) as f64 * gap;
            self.zone(zone, Rect { x: left, y: 0.0, w: wide, h: 0.0 });
            if zone == Zone::Web { self.middle = left + wide }
            left += wide + 70.0;
        }
        self.out.h = low + 24.0;
        for (_, rect) in &mut self.out.zones { rect.h = self.out.h }
        self.out.w = (left - 70.0).max(700.0);
        self.aside();
    }

    // ---- lines ----

    fn lines(&mut self) {
        let map = self.map;
        if let Some(trail) = self.out.trail.take() {
            let mut steps: Vec<(bool, usize, usize)> = trail.steps.iter().filter(|(a, b)| map.files[*a].layer != map.files[*b].layer && self.choice.between(map, *a, *b))
                .map(|(a, b)| (!(trail.start.contains(a) || trail.start.contains(b)), *a, *b)).collect();
            steps.sort_unstable();
            for (side, a, b) in steps {
                if let (Some(a), Some(b)) = (self.key(a), self.key(b)) { self.join(a, b, if side { Tone::Side } else { Tone::Main }) }
            }
            self.out.trail = Some(trail);
        }
        if let Some(relations) = self.out.relations.take() {
            let mut joined = Vec::new();
            for (a, b) in &relations.pairs {
                if !self.choice.between(map, *a, *b) { continue }
                let (Some(mut x), Some(mut y)) = (self.key(*a), self.key(*b)) else { continue };
                let (fa, fb) = (&map.files[*a], &map.files[*b]);
                // From an open feature out, one line for all of it.
                if (fa.zone, fa.home) != (fb.zone, fb.home) {
                    if matches!(x, Key::Cell(..)) { x = Key::Node(fa.zone, fa.home) }
                    if matches!(y, Key::Cell(..)) { y = Key::Node(fb.zone, fb.home) }
                }
                let other = matches!((x, y), (Key::Cell(..), Key::Cell(..))) && fa.topic != fb.topic;
                joined.push((other, x, y));
            }
            joined.sort_unstable();
            for (other, a, b) in joined { self.join(a, b, if other { Tone::Faint } else { Tone::Related }) }
            self.out.relations = Some(relations);
        }
        let told: Option<HashSet<(Key, Key)>> = (self.choice.layers != 0).then(|| {
            map.pairs.iter().filter(|(a, b)| self.choice.between(map, *a, *b)).filter_map(|(a, b)| Some((self.key(*a)?, self.key(*b)?))).collect()
        });
        let shown = |a: Key, b: Key| told.as_ref().is_none_or(|t| t.contains(&(a, b)));
        match (self.choice.view, self.choice.open.filter(|g| self.feature(*g))) {
            (View::Layers, _) => {
                let mut steps = BTreeSet::new();
                for flow in &map.flows {
                    for (a, b) in std::iter::once((flow.from, flow.to)).chain(flow.via.iter().map(|v| (flow.to, *v))) {
                        let (fa, fb) = (&map.files[a], &map.files[b]);
                        if fa.group == fb.group && fa.placed() && fb.placed() && fa.layer < fb.layer
                            && let (Some(a), Some(b)) = (self.key(a), self.key(b)) { steps.insert((a, b)); }
                    }
                }
                for (a, b) in steps { if shown(a, b) { self.join(a, b, Tone::Plain) } }
            }
            (View::Features, Some(group)) => {
                for flow in &map.flows {
                    let (a, b) = (&map.files[flow.from], &map.files[flow.to]);
                    if a.group == group && b.group == group && a.topic == b.topic && a.layer != b.layer && self.choice.between(map, flow.from, flow.to)
                        && let (Some(a), Some(b)) = (self.key(flow.from), self.key(flow.to)) { self.join(a, b, Tone::Plain) }
                }
            }
            (View::Features, None) if !self.fixed.is_empty() || !map.shape.calls.is_empty() => {
                let mut links: Vec<_> = self.fixed.keys().copied().collect();
                links.sort_unstable();
                for (a, b) in links { if shown(a, b) { self.join(a, b, Tone::Plain) } }
                for (i, group) in map.shape.calls.iter().enumerate() {
                    let (a, b) = (Key::Node(Zone::Web, *group), Key::Node(Zone::Server, *group));
                    self.lanes = i;
                    if shown(a, b) { self.join(a, b, Tone::Plain) }
                }
            }
            _ => {}
        }
        self.out.lines.sort_by_key(|l| l.tone);
    }

    fn join(&mut self, a: Key, b: Key, tone: Tone) {
        let (Some(p), Some(q)) = (self.out.places.get(&a).copied(), self.out.places.get(&b).copied()) else { return };
        if a == b || !self.drawn.insert((a, b)) { return }
        let lane = self.lanes;
        self.lanes += 1;
        let node = |k: Key| matches!(k, Key::Node(..) | Key::Slot(..));
        let zone = |k: Key| if let Key::Node(z, _) = k { z } else { Zone::Server };
        let mut back = false;
        let path = if !node(a) || !node(b) {
            inside(&p, &q)
        } else if self.choice.view == View::Layers {
            if zone_is_aside(a) || zone_is_aside(b) { if q.y < p.y { back = true; self.rows(&q, &p) } else { self.rows(&p, &q) } } else { columns(&p, &q, lane) }
        } else if let Some(path) = self.fixed.get(&(a, b)) {
            path.clone()
        } else if let Some(path) = self.fixed.get(&(b, a)) {
            back = true;
            path.clone()
        } else if zone(a) != zone(b) && zone(a) != Zone::Aside && zone(b) != Zone::Aside {
            back = p.x > q.x;
            if back { self.lane(&q, &p, lane % 5) } else { self.lane(&p, &q, lane % 5) }
        } else if p.y == q.y {
            self.lane(&p, &q, lane % 4)
        } else {
            back = q.y < p.y;
            if back { self.rows(&q, &p) } else { self.rows(&p, &q) }
        };
        let dim = tone == Tone::Plain && (self.out.trail.is_some() || self.out.relations.is_some());
        self.out.lines.push(Line { from: a, to: b, path, tone, back, dim });
    }

    fn boxes(&self) -> impl Iterator<Item = &Rect> {
        self.out.places.iter().filter(|(k, _)| matches!(k, Key::Node(..) | Key::Slot(..))).map(|(_, r)| r)
    }

    /// Between the two sides, or between two of the same row: over the row, in one curve.
    fn lane(&self, p: &Rect, q: &Rect, n: usize) -> Path {
        let web = |r: &Rect| r.x < self.middle;
        let across = web(p) != web(q);
        let same = |r: &Rect, o: &Rect| o != r && o.y < r.bottom() && o.bottom() > r.y;
        let clear = across && !self.boxes().any(|o| same(p, o) && o.x > p.x && web(o)) && !self.boxes().any(|o| same(q, o) && o.x < q.x && !web(o));
        let gutter = |path: Path, to: f64| {
            let (_, y) = path.end();
            let path = path.line((self.middle, y));
            path.curve((self.middle + GUTTER / 2.0, y), (self.middle + GUTTER / 2.0, to), (self.middle + GUTTER, to))
        };
        if clear {
            let (a, b) = (p.middle().1, q.middle().1);
            return gutter(Path::new((p.right(), a)), b).line((q.x, b));
        }
        let way = if q.x > p.x { 1.0 } else { -1.0 };
        let (x, to) = (p.middle().0 + way * p.w * 0.2, q.middle().0 - way * q.w * 0.2);
        let (up, over) = (p.y - 13.0 - n as f64 * 8.0, q.y - 13.0 - n as f64 * 8.0);
        let round = 30.0 * way;
        let mut path = Path::new((x, p.y)).curve((x, up), (x, up), (x + round, up));
        if across && up != over { path = gutter(path, over) }
        path.line((to - round, over)).curve((to, over), (to, over), (to, q.y))
    }

    /// A line without a place kept goes down by the gaps of each row.
    fn rows(&self, p: &Rect, q: &Rect) -> Path {
        let mut rows: BTreeMap<i64, Vec<Rect>> = BTreeMap::new();
        for r in self.boxes().filter(|r| r.y >= p.bottom() - 1.0 && r.bottom() <= q.y + 1.0) {
            rows.entry(r.y.round() as i64).or_default().push(*r);
        }
        let lean = (q.middle().0 - p.middle().0) / 6.0;
        let start = p.middle().0 + lean.clamp(-p.w / 3.0, p.w / 3.0);
        let end = q.middle().0 - lean.clamp(-q.w / 3.0, q.w / 3.0);
        let mut path = Path::new((start, p.bottom()));
        while let Some((_, mut row)) = rows.pop_first() {
            // The two sides are not in the same rows: what overlaps is crossed at once.
            let mut low = row.iter().map(Rect::bottom).fold(0.0, f64::max);
            while let Some(next) = rows.first_entry().filter(|e| (*e.key() as f64) < low + 4.0) {
                row.extend(next.remove());
                low = row.iter().map(Rect::bottom).fold(low, f64::max);
            }
            let top = row.iter().map(|r| r.y).fold(f64::INFINITY, f64::min);
            let (x, y) = path.end();
            let ideal = x + (end - x) * ((top - y) / (q.y - y).max(1.0)).clamp(0.0, 1.0);
            let free = |x: f64| !row.iter().any(|r| x > r.x - 8.0 && x < r.right() + 8.0);
            let gap = [x, end, ideal].into_iter().chain(row.iter().flat_map(|r| [r.x - 10.0, r.right() + 10.0])).filter(|x| free(*x))
                .min_by(|a, b| (a - ideal).abs().total_cmp(&(b - ideal).abs())).unwrap_or(ideal);
            path = path.fall((gap, top)).line((gap, low));
        }
        path.fall((end, q.y))
    }
}

fn zone_is_aside(key: Key) -> bool {
    matches!(key, Key::Node(Zone::Aside, _))
}

/// Between two cells of an open feature.
fn inside(p: &Rect, q: &Rect) -> Path {
    let (a, b) = (p.middle().1, q.middle().1);
    if q.x >= p.right() { return Path::new((p.right(), a)).slide((q.x, b)) }
    if q.right() <= p.x { return Path::new((p.x, a)).slide((q.right(), b)) }
    let far = p.right().max(q.right()) + 24.0;
    Path::new((p.right(), a)).curve((far, a), (far, b), (q.right(), b))
}

/// With the layers as columns: straight to the next one, and between rows when it skips some.
fn columns(p: &Rect, q: &Rect, n: usize) -> Path {
    let (_, gap, row) = COLUMN;
    let (a, b) = (p.middle().1, q.middle().1);
    let aside = (n % 5) as f64 * 3.0 - 6.0;
    if p.x == q.x {
        let next = if q.y > p.y { q.y - p.bottom() } else { p.y - q.bottom() };
        if next <= row + 2.0 {
            let x = p.middle().0 + aside;
            return if q.y > p.y { Path::new((x, p.bottom())).line((x, q.y)) } else { Path::new((x, p.y)).line((x, q.bottom())) };
        }
        let far = p.right() + gap * 0.62 + aside;
        return Path::new((p.right(), a)).curve((far, a), (far, b), (q.right(), b));
    }
    let way = if q.x > p.x { 1.0 } else { -1.0 };
    let (from, to) = if way > 0.0 { (p.right(), q.x) } else { (p.x, q.right()) };
    if (to - from).abs() < p.w { return Path::new((from, a)).slide((to, b)) }
    let between = if q.y > p.y { q.y - row / 2.0 } else { q.bottom() + row / 2.0 } + aside * 1.4;
    let turn = gap * 0.95 * way;
    Path::new((from, a)).curve((from + turn * 0.7, a), (from + turn * 0.3, between), (from + turn, between))
        .line((to - turn, between))
        .curve((to - turn * 0.3, between), (to - turn * 0.7, b), (to, b))
}

#[cfg(test)]
mod tests {
    use super::super::tests::shop;
    use super::*;

    fn scene(map: &Map, choice: &Choice) -> Scene {
        Scene::new(map, choice, &|g| map.groups[g].name.chars().count() as f64 * 8.0 + 20.0)
    }

    fn points(path: &Path) -> Vec<Point> {
        let mut out = vec![path.start];
        let mut at = path.start;
        for step in &path.steps {
            let (a, b, to) = match *step { Step::Line(p) => (at, p, p), Step::Curve(a, b, p) => (a, b, p) };
            for i in 1..=40 {
                let (t, u) = (i as f64 / 40.0, 1.0 - i as f64 / 40.0);
                let mix = |p0: f64, p1: f64, p2: f64, p3: f64| u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3;
                out.push((mix(at.0, a.0, b.0, to.0), mix(at.1, a.1, b.1, to.1)));
            }
            at = to;
        }
        out
    }

    /// The boxes that a line goes behind of, other than its own.
    fn behind(scene: &Scene) -> Vec<String> {
        let mut out = Vec::new();
        for line in &scene.lines {
            for (key, r) in scene.places.iter().filter(|(k, _)| **k != line.from && **k != line.to && matches!(k, Key::Node(..) | Key::Slot(..))) {
                let r = Rect { x: r.x + 3.0, y: r.y + 3.0, w: r.w - 6.0, h: r.h - 6.0 };
                if points(&line.path).iter().filter(|p| r.has(**p)).count() > 1 { out.push(format!("{:?} > {:?} by {key:?}", line.from, line.to)) }
            }
        }
        out
    }

    fn apart(scene: &Scene) {
        let boxes: Vec<_> = scene.items.iter().filter(|i| matches!(i.kind, Kind::Node | Kind::Cell | Kind::Files(_))).collect();
        for (i, a) in boxes.iter().enumerate() {
            for b in &boxes[i + 1..] {
                assert!(a.rect.right() <= b.rect.x || b.rect.right() <= a.rect.x || a.rect.bottom() <= b.rect.y || b.rect.bottom() <= a.rect.y, "{:?} over {:?}", a.key, b.key);
            }
        }
    }

    fn folders(map: &Map) -> BTreeSet<String> {
        map.files.iter().flat_map(|f| f.path.match_indices('/').map(|(at, _)| f.path[..=at].to_owned()).collect::<Vec<_>>()).collect()
    }

    /// What has to hold for any project, whatever is chosen in it.
    pub(crate) fn check(map: &Map) {
        for view in [View::Features, View::Layers] {
            let base = scene(map, &Choice { view, ..Default::default() });
            apart(&base);
            assert_eq!(behind(&base), Vec::<String>::new(), "{view:?}");
            let shown: BTreeSet<usize> = base.items.iter().flat_map(|i| i.files.iter().copied()).collect();
            assert!((0..map.files.len()).all(|f| shown.contains(&f)));
            for layers in 1..(1 << LAYERS) - 1 {
                let some = scene(map, &Choice { view, layers, ..Default::default() });
                assert_eq!(some.places, base.places, "a layer moved the boxes");
                for line in &some.lines {
                    let told = map.pairs.iter().any(|(a, b)| {
                        let on = |f: &usize| map.files[*f].layer.is_some_and(|l| layers & (1 << l) != 0);
                        key_files(map, line.from).contains(a) && key_files(map, line.to).contains(b) && if layers.count_ones() == 1 { on(a) || on(b) } else { on(a) && on(b) }
                    });
                    assert!(told, "{:?} > {:?} with {layers:b}", line.from, line.to);
                }
            }
            for folder in folders(map) {
                let s = scene(map, &Choice { view, picked: Some(Picked::Folder(folder.clone())), ..Default::default() });
                assert_eq!(s.places, base.places);
                let r = s.relations.as_ref().unwrap();
                for item in &s.items {
                    let related = item.files.iter().any(|f| r.has(*f));
                    assert_eq!(item.mark == Mark::Related, related && item.mark != Mark::Own, "{folder}: {:?}", item.key);
                    if item.mark == Mark::Related {
                        assert!(s.lines.iter().any(|l| l.tone == Tone::Related && (l.from == item.key || l.to == item.key)), "{folder}: no line to {:?}", item.key);
                    }
                }
            }
        }
        for group in 0..map.groups.len() {
            let s = scene(map, &Choice { open: Some(group), ..Default::default() });
            apart(&s);
            for file in (0..map.files.len()).filter(|f| map.files[*f].group == group && map.files[*f].placed()) {
                let s = scene(map, &Choice { open: Some(group), topic: Some(file), file: Some(file), ..Default::default() });
                let lit = s.items.iter().any(|i| i.mark == Mark::Lit && matches!(&i.kind, Kind::Files(inner) if inner.iter().any(|x| x.file == file && x.lit)));
                assert!(lit, "{}", map.files[file].path);
            }
        }
    }

    #[test]
    fn nothing_overlaps_and_every_relation_has_its_line() {
        check(&shop());
    }

    /// `WYSS_MAP_PROJECTS`: folders of real projects, apart with `:`.
    #[test]
    #[ignore = "reads the projects of this computer"]
    fn real_projects_hold_too() {
        for root in std::env::var("WYSS_MAP_PROJECTS").expect("WYSS_MAP_PROJECTS").split(':') {
            let project = crate::project::Project { root: root.into(), has_git: true };
            let started = std::time::Instant::now();
            let (map, stamp) = super::super::read(&project, super::super::Since::Head, None, &|| false).unwrap().unwrap();
            let took = started.elapsed();
            assert!(super::super::read(&project, super::super::Since::Head, Some(stamp), &|| false).unwrap().is_none());
            let started = std::time::Instant::now();
            let s = scene(&map, &Choice::default());
            println!("{root}: {} files, {} pairs, {} flows, {} features, read in {took:?}, drawn in {:?}, {:.0}x{:.0}", map.files.len(), map.pairs.len(), map.flows.len(),
                map.groups.iter().filter(|g| g.kind == GroupKind::Feature).count(), started.elapsed(), s.w, s.h);
            for n in &map.nodes { print!("{:?} {} {}; ", n.zone, map.groups[n.group].name, n.files.len()) }
            println!();
            for side in 0..2 {
                let r = Rows::new(&map.shape, side, &|_| 120.0);
                for row in &r.rows { print!("{}+{} ", row.iter().filter(|s| r.slots[**s].node.is_some()).count(), row.iter().filter(|s| r.slots[**s].node.is_none()).count()) }
                println!("-> {:.0}", r.width);
            }
            check(&map);
        }
    }

    #[test]
    fn a_choice_survives_a_new_reading() {
        let old = shop();
        let path = "apps/api/src/modules/ventas/application/orders.ts";
        let entries = std::iter::once(("a.md".to_owned(), None)).chain(old.files.iter().filter(|f| !f.path.contains("stock")).map(|f| (f.path.clone(), f.text.as_deref().map(str::to_owned))));
        let new = Map::new("shop".into(), entries.collect());
        let file = old.file(path);
        let stock = old.groups.iter().position(|g| g.name == "stock");
        let kept = Choice { file, topic: file, open: stock, picked: Some(Picked::Folder("apps/web/".into())), query: "x".into(), ..Default::default() }.carry(&old, &new);
        assert_eq!(kept, Choice { file: new.file(path), topic: new.file(path), picked: Some(Picked::Folder("apps/web/".into())), query: "x".into(), ..Default::default() });
    }

    #[test]
    fn a_click_finds_the_innermost() {
        let map = shop();
        let file = map.file("apps/api/src/modules/ventas/application/orders.ts").unwrap();
        let s = scene(&map, &Choice { open: Some(map.files[file].group), topic: Some(file), ..Default::default() });
        assert_eq!(s.at(s.places[&Key::File(file)].middle()), Some(Key::File(file)));
        assert_eq!(s.at((-5.0, -5.0)), None);
        let node = Key::Node(Zone::Aside, map.groups.iter().position(|g| g.kind == GroupKind::Documents).unwrap());
        assert_eq!(s.at(s.places[&node].middle()), Some(node));
    }
}
