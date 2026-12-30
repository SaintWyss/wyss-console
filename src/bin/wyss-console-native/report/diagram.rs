//! Places the boxes and lines of a graph by layers: layers, order, positions, channels. The agent
//! gives no positions, so several arrangements are tried and the clearest one is kept.
use std::collections::{BTreeMap, BTreeSet};

pub type Point = (f64, f64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    fn meets(&self, other: &Rect) -> bool {
        self.x < other.x + other.w - 0.5
            && other.x < self.x + self.w - 0.5
            && self.y < other.y + other.h - 0.5
            && other.y < self.y + self.h - 0.5
    }
}

#[derive(Clone, Copy)]
pub struct Shape {
    pub w: f64,
    pub h: f64,
    pub initial: bool,
}

#[derive(Clone, Copy)]
pub struct Link {
    pub from: usize,
    pub to: usize,
    /// Width of its text; 0 without text.
    pub text: f64,
}

pub struct Drawing {
    pub boxes: Vec<Rect>,
    /// One per link, from its origin to its end.
    pub lines: Vec<Vec<Point>>,
    /// Center and baseline of the text of each link.
    pub labels: Vec<Option<Point>>,
    pub width: f64,
    pub height: f64,
    /// Lines over boxes and texts over each other.
    pub clashes: usize,
}

const MARGIN: f64 = 14.0;
const STUB: f64 = 12.0;
/// Between two groups of boxes with no line from one to the other.
const APART: f64 = 16.0;
const LANE: f64 = 11.0;
const TEXT_LINE: f64 = 16.0;
const TRIES: u32 = 12;

impl Drawing {
    pub fn scale(&self, width: f64, height: f64) -> f64 {
        (width / self.width).min(height / self.height).min(1.25)
    }

    fn score(&self, width: f64, height: f64) -> f64 {
        self.scale(width, height) - 0.12 * self.clashes as f64
    }
}

/// The clearest of several arrangements for a space of about this size. Groups with no line between
/// them are drawn on their own and put together, in a row or in a column.
pub fn draw(shapes: &[Shape], links: &[Link], width: f64, height: f64) -> Drawing {
    let groups = groups(shapes.len(), links);
    if groups.len() < 2 {
        return draw_group(shapes, links, width, height);
    }
    let count = groups.len() as f64;
    let mut best: Option<Drawing> = None;
    for (wide, tall) in [(width, height), (width / count, height), (width, height / count)] {
        let drawn: Vec<_> = groups.iter().map(|group| {
            let own: Vec<_> = group.iter().map(|&v| shapes[v]).collect();
            let place = |v: usize| group.iter().position(|&g| g == v);
            let (which, inside): (Vec<_>, Vec<_>) = links.iter().enumerate()
                .filter_map(|(k, l)| Some((k, Link { from: place(l.from)?, to: place(l.to)?, text: l.text }))).unzip();
            (group, which, draw_group(&own, &inside, wide, tall))
        }).collect();
        for row in [true, false] {
            let next = together(&drawn, shapes.len(), links.len(), row);
            if best.as_ref().is_none_or(|b| next.score(width, height) > b.score(width, height)) {
                best = Some(next);
            }
        }
    }
    best.unwrap_or_else(|| draw_group(shapes, links, width, height))
}

/// The boxes joined by lines, group by group. Those without lines go with the last group, below it.
fn groups(count: usize, links: &[Link]) -> Vec<Vec<usize>> {
    let mut group: Vec<usize> = (0..count).collect();
    for l in links {
        let (from, to) = (group[l.from], group[l.to]);
        group.iter_mut().filter(|g| **g == to).for_each(|g| *g = from);
    }
    let mut all: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (v, g) in group.into_iter().enumerate() {
        all.entry(g).or_default().push(v);
    }
    let (mut joined, loose): (Vec<_>, Vec<_>) = all.into_values().partition(|g| g.len() > 1);
    match joined.last_mut() {
        Some(last) => last.extend(loose.into_iter().flatten()),
        None => joined.push((0..count).collect()),
    }
    joined
}

fn together(drawn: &[(&Vec<usize>, Vec<usize>, Drawing)], boxes: usize, links: usize, row: bool) -> Drawing {
    let most = |f: fn(&Drawing) -> f64| drawn.iter().map(|d| f(&d.2)).fold(0.0, f64::max);
    let (wide, tall) = (most(|d| d.width), most(|d| d.height));
    let mut all = Drawing {
        boxes: vec![Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }; boxes],
        lines: vec![Vec::new(); links],
        labels: vec![None; links],
        width: 0.0,
        height: 0.0,
        clashes: 0,
    };
    let mut at = 0.0;
    for (group, which, d) in drawn {
        let (dx, dy) = if row { (at, (tall - d.height) / 2.0) } else { ((wide - d.width) / 2.0, at) };
        let moved = |(x, y): Point| (x + dx, y + dy);
        for (&v, b) in group.iter().zip(&d.boxes) {
            all.boxes[v] = Rect { x: b.x + dx, y: b.y + dy, ..*b };
        }
        for (i, &k) in which.iter().enumerate() {
            all.lines[k] = d.lines[i].iter().copied().map(moved).collect();
            all.labels[k] = d.labels[i].map(moved);
        }
        all.clashes += d.clashes;
        at += if row { d.width } else { d.height } + APART;
    }
    (all.width, all.height) = if row { (at - APART, tall) } else { (wide, at - APART) };
    all
}

fn draw_group(shapes: &[Shape], links: &[Link], width: f64, height: f64) -> Drawing {
    let mut best = arrange(shapes, links, true, 0);
    for seed in 0..TRIES {
        for across in [true, false] {
            if seed > 1 && best.clashes == 0 {
                return best;
            }
            let next = arrange(shapes, links, across, seed);
            if next.score(width, height) > best.score(width, height) {
                best = next;
            }
        }
    }
    best
}

/// Increasing positions, as near as they can be to the wanted ones, at least `offsets` apart.
fn spread(wanted: &[f64], offsets: &[f64]) -> Vec<f64> {
    let mut blocks: Vec<(f64, usize)> = Vec::new();
    for (want, offset) in wanted.iter().zip(offsets) {
        blocks.push((want - offset, 1));
        while let [.., (before, m), (last, n)] = blocks[..]
            && before > last
        {
            blocks.truncate(blocks.len() - 2);
            blocks.push(((last * n as f64 + before * m as f64) / (n + m) as f64, n + m));
        }
    }
    let flat = blocks.iter().flat_map(|&(value, count)| std::iter::repeat_n(value, count));
    flat.zip(offsets).map(|(value, offset)| value + offset).collect()
}

/// Which links go backwards, so that the rest has no cycles.
fn backwards(count: usize, links: &[(usize, usize)], start: &[usize]) -> BTreeSet<usize> {
    fn visit(at: usize, links: &[(usize, usize)], state: &mut [u8], back: &mut BTreeSet<usize>) {
        state[at] = 1;
        for (k, &(from, to)) in links.iter().enumerate() {
            if from == at {
                match state[to] {
                    0 => visit(to, links, state, back),
                    1 => { back.insert(k); }
                    _ => {}
                }
            }
        }
        state[at] = 2;
    }
    let (mut state, mut back) = (vec![0; count], BTreeSet::new());
    for &node in start {
        if state[node] == 0 {
            visit(node, links, &mut state, &mut back);
        }
    }
    back
}

/// Vertices in layers: the boxes and, where a link crosses a layer, a bend that holds its place.
struct Layers {
    rows: Vec<Vec<usize>>,
    layer: Vec<usize>,
    /// (from, to, link), always between neighbouring layers.
    steps: Vec<(usize, usize, usize)>,
    up: Vec<Vec<usize>>,
    down: Vec<Vec<usize>>,
}

impl Layers {
    fn crossings(&self) -> usize {
        let mut place = vec![0; self.layer.len()];
        for row in &self.rows {
            for (i, &v) in row.iter().enumerate() {
                place[v] = i;
            }
        }
        let mut count = 0;
        for (i, &(a, b, _)) in self.steps.iter().enumerate() {
            for &(c, d, _) in &self.steps[i + 1..] {
                let crossed = place[a].cmp(&place[c]) as i8 * place[b].cmp(&place[d]) as i8 == -1;
                count += usize::from(self.layer[a] == self.layer[c] && crossed);
            }
        }
        count
    }

    fn untangle(&mut self) {
        let (mut fewest, mut best) = (self.crossings(), self.rows.clone());
        let last = self.rows.len();
        for round in 0..30 {
            let order: Vec<usize> = if round % 2 == 0 { (1..last).collect() } else { (0..last.saturating_sub(1)).rev().collect() };
            for l in order {
                let mut place = vec![0.0; self.layer.len()];
                for row in &self.rows {
                    for (i, &v) in row.iter().enumerate() {
                        place[v] = i as f64;
                    }
                }
                let near = if round % 2 == 0 { &self.up } else { &self.down };
                let middle = |v: usize| {
                    if near[v].is_empty() { place[v] } else { near[v].iter().map(|&u| place[u]).sum::<f64>() / near[v].len() as f64 }
                };
                self.rows[l].sort_by(|&a, &b| middle(a).total_cmp(&middle(b)));
                for i in 1..self.rows[l].len() {
                    let before = self.crossings();
                    self.rows[l].swap(i - 1, i);
                    if self.crossings() >= before {
                        self.rows[l].swap(i - 1, i);
                    }
                }
            }
            let now = self.crossings();
            if now < fewest {
                (fewest, best) = (now, self.rows.clone());
            }
        }
        self.rows = best;
    }
}

/// `across`: layers go from left to right; if not, from top to bottom. Inside, "along" is the
/// direction of the layers and "side" the other one.
fn arrange(shapes: &[Shape], links: &[Link], across: bool, seed: u32) -> Drawing {
    let count = shapes.len();
    let mut chance = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    let real: Vec<usize> = (0..links.len()).filter(|&k| links[k].from != links[k].to).collect();
    let used: BTreeSet<usize> = real.iter().flat_map(|&k| [links[k].from, links[k].to]).collect();

    let mut ends: Vec<(usize, usize)> = links.iter().map(|l| (l.from, l.to)).collect();
    let fed: BTreeSet<usize> = real.iter().map(|&k| links[k].to).collect();
    let mut start: Vec<usize> = used.iter().copied().collect();
    start.sort_by_key(|v| (!shapes[*v].initial, fed.contains(v)));
    let plain: Vec<_> = real.iter().map(|&k| ends[k]).collect();
    let back: BTreeSet<usize> = backwards(count, &plain, &start).into_iter().map(|i| real[i]).collect();
    for &k in &back {
        ends[k] = (ends[k].1, ends[k].0);
    }

    let mut layer = vec![0; count];
    for _ in &used {
        for &k in &real {
            layer[ends[k].1] = layer[ends[k].1].max(layer[ends[k].0] + 1);
        }
    }
    for &v in &used {
        if !real.iter().any(|&k| ends[k].1 == v) {
            layer[v] = real.iter().filter(|&&k| ends[k].0 == v).map(|&k| layer[ends[k].1]).min().unwrap_or(1) - 1;
        }
    }

    // Size of each vertex along and to the side.
    let mut along: Vec<f64> = shapes.iter().map(|s| if across { s.w } else { s.h }).collect();
    let mut side: Vec<f64> = shapes.iter().map(|s| if across { s.h } else { s.w }).collect();
    let mut rows = vec![Vec::new(); used.iter().map(|&v| layer[v] + 1).max().unwrap_or(0)];
    for &v in &used {
        rows[layer[v]].push(v);
    }
    let mut steps = Vec::new();
    let mut chains: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for &k in &real {
        let (from, to) = ends[k];
        let mut chain = vec![from];
        let (first, last) = (layer[from] + 1, layer[to]);
        for (l, row) in rows.iter_mut().enumerate().take(last).skip(first) {
            let bend = layer.len();
            layer.push(l);
            row.push(bend);
            along.push(20.0);
            side.push(20.0);
            chain.push(bend);
        }
        chain.push(to);
        steps.extend(chain.windows(2).map(|w| (w[0], w[1], k)));
        chains.insert(k, chain);
    }
    let bend = |v: usize| v >= count;
    let (mut up, mut down) = (vec![Vec::new(); layer.len()], vec![Vec::new(); layer.len()]);
    for &(a, b, _) in &steps {
        down[a].push(b);
        up[b].push(a);
    }
    // Each side of a box is long enough for its line ends.
    for &v in &used {
        let most = up[v].len().max(down[v].len()) + 1;
        side[v] = side[v].max(most as f64 * if across { 21.0 } else { 24.0 });
    }
    let mut layers = Layers { rows, layer, steps, up, down };
    layers.untangle();
    let Layers { rows, layer, steps, up, down } = layers;

    // Middle of each vertex to the side.
    let gap = if across { 26.0 } else { 34.0 } + f64::from(seed % 4) * 10.0;
    let mut middle = vec![0.0; layer.len()];
    for row in &rows {
        let mut at = 0.0;
        for &v in row {
            middle[v] = at + side[v] / 2.0;
            at += side[v] + gap;
        }
    }
    for round in 0..40 {
        for i in 0..rows.len() {
            let row = &rows[if round % 2 == 0 { i } else { rows.len() - 1 - i }];
            let mut offsets = vec![0.0];
            for w in row.windows(2) {
                let between = if bend(w[0]) && bend(w[1]) { 10.0 } else { gap };
                offsets.push(offsets[offsets.len() - 1] + (side[w[0]] + side[w[1]]) / 2.0 + between);
            }
            let wanted: Vec<f64> = row.iter().map(|&v| {
                let mut near = if round % 2 == 0 { up[v].clone() } else { down[v].clone() };
                if near.is_empty() {
                    near = up[v].iter().chain(&down[v]).copied().collect();
                }
                if near.is_empty() { middle[v] } else { near.iter().map(|&u| middle[u]).sum::<f64>() / near.len() as f64 }
            }).collect();
            for (&v, at) in row.iter().zip(spread(&wanted, &offsets)) {
                middle[v] = at;
            }
        }
    }

    // Where each step leaves and enters.
    let mut leave: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    let mut enter: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for v in 0..layer.len() {
        for out in [true, false] {
            let mut own: Vec<_> = steps.iter().filter(|s| if out { s.0 == v } else { s.1 == v }).collect();
            own.sort_by(|x, y| if out { middle[x.1].total_cmp(&middle[y.1]) } else { middle[x.0].total_cmp(&middle[y.0]) });
            let apart = (side[v] / (own.len() + 1) as f64).min(40.0);
            for (j, s) in own.iter().enumerate() {
                let at = if bend(v) { middle[v] } else { middle[v] + (j as f64 - (own.len() - 1) as f64 / 2.0) * apart };
                if out { leave.insert((v, s.2), at); } else { enter.insert((v, s.2), at); }
            }
        }
    }
    // A line leaves level with its end when the box reaches that far.
    for v in 0..count {
        let mut own: Vec<_> = steps.iter().filter(|s| s.0 == v).collect();
        if own.is_empty() {
            continue;
        }
        own.sort_by(|x, y| enter[&(x.1, x.2)].total_cmp(&enter[&(y.1, y.2)]));
        let apart = (side[v] / (own.len() + 1) as f64).min(18.0);
        let (low, high) = (middle[v] - side[v] / 2.0 + 10.0, middle[v] + side[v] / 2.0 - 10.0);
        let offsets: Vec<f64> = (0..own.len()).map(|j| j as f64 * apart).collect();
        let rest = offsets[own.len() - 1];
        let wanted: Vec<f64> = own.iter().zip(&offsets)
            .map(|(s, o)| enter[&(s.1, s.2)].max(low + o).min(high - (rest - o))).collect();
        for (s, at) in own.iter().zip(spread(&wanted, &offsets)) {
            leave.insert((v, s.2), at);
        }
    }

    // Between two layers, each line turns in a lane of its own.
    let deep: Vec<f64> = rows.iter().map(|row| row.iter().map(|&v| along[v]).fold(0.0, f64::max)).collect();
    let mut begin = vec![0.0];
    let mut lanes: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for l in 0..rows.len().saturating_sub(1) {
        let mut own: Vec<_> = steps.iter().filter(|s| layer[s.0] == l).copied().collect();
        own.sort_by(|x, y| {
            let turn = |s: &(usize, usize, usize)| (leave[&(s.0, s.2)] - enter[&(s.1, s.2)]).abs();
            turn(x).total_cmp(&turn(y))
        });
        let mut taken: Vec<Vec<(f64, f64)>> = Vec::new();
        for &(a, b, k) in &own {
            let (from, to) = (leave[&(a, k)], enter[&(b, k)]);
            if (from - to).abs() < 1.5 {
                enter.insert((b, k), if bend(b) { from } else { to });
                continue;
            }
            let (low, high) = (from.min(to) - 6.0, from.max(to) + 6.0);
            let free = taken.iter().position(|lane| lane.iter().all(|&(x, y)| high < x || low > y));
            let lane = free.unwrap_or_else(|| { taken.push(Vec::new()); taken.len() - 1 });
            taken[lane].push((low, high));
            lanes.insert((l, k), lane);
        }
        if seed > 0 {
            let mut order: Vec<usize> = (0..taken.len()).collect();
            for i in (1..order.len()).rev() {
                chance = chance.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                order.swap(i, (chance >> 16) as usize % (i + 1));
            }
            for &(_, _, k) in &own {
                if let Some(lane) = lanes.get_mut(&(l, k)) {
                    *lane = order[*lane];
                }
            }
        }
        let texts = || own.iter().filter(|s| !bend(s.1) && links[s.2].text > 0.0);
        let room = if across {
            texts().map(|s| links[s.2].text).fold(0.0, f64::max) + 16.0
        } else {
            // Texts side by side share a row.
            let mut ends: Vec<f64> = Vec::new();
            let mut level: Vec<(f64, f64)> = texts().map(|s| (enter[&(s.1, s.2)], links[s.2].text)).collect();
            level.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (at, text) in level {
                match ends.iter_mut().find(|end| **end + 6.0 < at) {
                    Some(end) => *end = at + text,
                    None => ends.push(at + text),
                }
            }
            // Half of the tries leave a row for each, for the texts that have to move.
            let rows = if seed.is_multiple_of(2) { ends.len() } else { texts().count() };
            TEXT_LINE * rows.min(4) as f64 + 4.0
        };
        // The links of a box to itself go above it.
        let loops = |v: usize| links.iter().filter(|k| k.from == v && k.to == v).count();
        let above = if across { 0 } else { rows[l + 1].iter().map(|&v| loops(v)).max().unwrap_or(0) };
        begin.push(begin[l] + deep[l] + STUB + taken.len() as f64 * LANE + room + 10.0 + 20.0 * above as f64);
    }

    let turn = |(along, side): Point| if across { (along, side) } else { (side, along) };
    let mut boxes = vec![Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }; count];
    for &v in &used {
        let (x, y) = turn((begin[layer[v]], middle[v] - side[v] / 2.0));
        let (w, h) = turn((along[v], side[v]));
        boxes[v] = Rect { x, y, w, h };
    }
    let mut lines = vec![Vec::new(); links.len()];
    let mut labels: Vec<Option<Point>> = vec![None; links.len()];
    for (&k, chain) in &chains {
        let mut points: Vec<Point> = Vec::new();
        for w in chain.windows(2) {
            let (a, b, l) = (w[0], w[1], layer[w[0]]);
            let (from, to) = (leave[&(a, k)], enter[&(b, k)]);
            points.push((begin[l] + if bend(a) { deep[l] } else { along[a] }, from));
            if let Some(&lane) = lanes.get(&(l, k)) {
                let at = begin[l] + deep[l] + STUB + lane as f64 * LANE;
                points.extend([(at, from), (at, to)]);
            }
            points.push((begin[l + 1], to));
        }
        let text = links[k].text;
        if text > 0.0 {
            let (end, level) = points[points.len() - 1];
            labels[k] = Some(if across {
                (end - 13.0 - text / 2.0, level - 5.0)
            } else {
                let x = level + 5.0 + text / 2.0;
                let clear = |y: f64| (0..links.len()).all(|o| labels[o].is_none_or(|(ox, oy)| {
                    (y - oy).abs() >= 13.0 || (x - ox).abs() >= (text + links[o].text) / 2.0 + 3.0
                }));
                let rows = [0.0, 1.0, 2.0, 3.0].map(|j| end - 15.0 - j * TEXT_LINE);
                (x, rows.into_iter().find(|&y| clear(y)).unwrap_or(rows[3]))
            });
        }
        points.dedup_by(|a, b| (a.0 - b.0).abs() <= 0.2 && (a.1 - b.1).abs() <= 0.2);
        if back.contains(&k) {
            points.reverse();
        }
        lines[k] = points.into_iter().map(turn).collect();
    }

    // What nothing reaches goes in rows below.
    let edge = |f: fn(&Rect) -> f64| used.iter().map(|&v| f(&boxes[v])).fold(0.0, f64::max);
    let (wide, mut y) = (edge(|b| b.x + b.w).max(900.0), if used.is_empty() { 0.0 } else { edge(|b| b.y + b.h) + 44.0 });
    let (mut x, mut tall) = (0.0, 0.0_f64);
    for v in (0..count).filter(|v| !used.contains(v)) {
        let (w, h) = (shapes[v].w, shapes[v].h);
        if x > 0.0 && x + w > wide {
            (x, y, tall) = (0.0, y + tall + 24.0, 0.0);
        }
        boxes[v] = Rect { x, y, w, h };
        x += w + 24.0;
        tall = tall.max(h);
    }
    for (k, link) in links.iter().enumerate().filter(|(_, l)| l.from == l.to) {
        let b = boxes[link.from];
        // Several on one box go one around the other.
        let inside = links[..k].iter().filter(|l| l.from == link.from && l.to == l.from).count() as f64;
        let wider = inside.min(6.0) * 0.04;
        let (left, right) = (b.x + b.w * (0.3 - wider), b.x + b.w * (0.7 + wider));
        let top = b.y - 16.0 - 18.0 * inside;
        lines[k] = vec![(left, b.y), (left, top), (right, top), (right, b.y)];
        labels[k] = (link.text > 0.0).then_some((b.x + b.w / 2.0, top - 5.0));
    }
    settle(boxes, lines, labels, links)
}

fn written(at: Point, text: f64) -> Rect {
    Rect { x: at.0 - text / 2.0, y: at.1 - 10.0, w: text, h: 13.0 }
}

fn part(a: Point, b: Point) -> Rect {
    Rect { x: a.0.min(b.0) - 0.6, y: a.1.min(b.1) - 0.6, w: (a.0 - b.0).abs() + 1.2, h: (a.1 - b.1).abs() + 1.2 }
}

/// What the text of link `k` covers when written at `at`.
fn covered(k: usize, at: Point, boxes: &[Rect], lines: &[Vec<Point>], labels: &[Option<Point>], links: &[Link]) -> usize {
    let own = written(at, links[k].text);
    let texts = labels.iter().enumerate().filter(|(o, _)| *o != k)
        .filter(|(o, other)| other.is_some_and(|other| written(other, links[*o].text).meets(&own))).count();
    let crossed = lines.iter().flat_map(|line| line.windows(2)).filter(|w| part(w[0], w[1]).meets(&own)).count();
    boxes.iter().filter(|b| b.meets(&own)).count() + texts + crossed
}

/// A text that covers something looks for a free place along its line, from the end backwards.
fn move_texts(boxes: &[Rect], lines: &[Vec<Point>], labels: &mut [Option<Point>], links: &[Link]) {
    for k in 0..links.len() {
        let Some(now) = labels[k] else { continue };
        if covered(k, now, boxes, lines, labels, links) == 0 {
            continue;
        }
        let half = links[k].text / 2.0;
        let places = lines[k].windows(2).rev().flat_map(|w| {
            [0.5, 0.3, 0.7, 0.15, 0.85].into_iter().flat_map(move |t| {
                let (x, y) = (w[0].0 + (w[1].0 - w[0].0) * t, w[0].1 + (w[1].1 - w[0].1) * t);
                let level = (w[0].1 - w[1].1).abs() < 0.5;
                if level { [(x, y - 5.0), (x, y + 14.0)] } else { [(x + 5.0 + half, y + 4.0), (x - 5.0 - half, y + 4.0)] }
            })
        });
        let free = places.into_iter().find(|&at| covered(k, at, boxes, lines, labels, links) == 0);
        labels[k] = free.or(Some(now));
    }
}

/// Moves everything to start at the margin and counts what is on top of something else.
fn settle(mut boxes: Vec<Rect>, mut lines: Vec<Vec<Point>>, mut labels: Vec<Option<Point>>, links: &[Link]) -> Drawing {
    move_texts(&boxes, &lines, &mut labels, links);
    let texts = labels.iter().zip(links).filter_map(|(at, link)| at.map(|at| written(at, link.text)));
    let (mut low, mut high) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
    let corners = boxes.iter().copied().chain(texts).flat_map(|r| [(r.x, r.y), (r.x + r.w, r.y + r.h)]);
    for (x, y) in corners.chain(lines.iter().flatten().copied()) {
        low = (low.0.min(x), low.1.min(y));
        high = (high.0.max(x), high.1.max(y));
    }
    let move_by = (MARGIN - low.0, MARGIN - low.1);
    for b in &mut boxes {
        (b.x, b.y) = (b.x + move_by.0, b.y + move_by.1);
    }
    for (x, y) in lines.iter_mut().flatten().chain(labels.iter_mut().flatten()) {
        (*x, *y) = (*x + move_by.0, *y + move_by.1);
    }

    let mut clashes: usize = labels.iter().enumerate()
        .filter_map(|(k, at)| at.map(|at| covered(k, at, &boxes, &lines, &labels, links))).sum();
    let parts: Vec<(usize, Point, Point)> =
        lines.iter().enumerate().flat_map(|(k, line)| line.windows(2).map(move |w| (k, w[0], w[1]))).collect();
    for (i, &(k, a, b)) in parts.iter().enumerate() {
        let part = part(a, b);
        clashes += boxes.iter().filter(|r| Rect { x: r.x + 2.0, y: r.y + 2.0, w: r.w - 4.0, h: r.h - 4.0 }.meets(&part)).count();
        for &(other, c, d) in &parts[i + 1..] {
            let over = |a: Point, b: Point, c: Point, d: Point| {
                (a.0 - b.0).abs() < 0.5 && (c.0 - d.0).abs() < 0.5 && (a.0 - c.0).abs() < 2.0
                    && a.1.max(b.1).min(c.1.max(d.1)) - a.1.min(b.1).max(c.1.min(d.1)) > 3.0
            };
            let flip = |p: Point| (p.1, p.0);
            clashes += usize::from(other != k && (over(a, b, c, d) || over(flip(a), flip(b), flip(c), flip(d))));
        }
    }
    Drawing { boxes, lines, labels, width: high.0 - low.0 + 2.0 * MARGIN, height: high.1 - low.1 + 2.0 * MARGIN, clashes }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(w: f64, h: f64) -> Shape {
        Shape { w, h, initial: false }
    }

    fn link(from: usize, to: usize) -> Link {
        Link { from, to, text: 40.0 }
    }

    #[test]
    fn draws_a_chain_a_cycle_a_loop_and_a_loose_box() {
        let shapes = [shape(100.0, 40.0); 5];
        let links = [link(0, 1), link(1, 2), link(2, 0), link(3, 3)];
        let d = draw(&shapes, &links, 1400.0, 720.0);
        assert_eq!((d.clashes, d.boxes.len(), d.lines.len()), (0, 5, 4));
        // Every line starts and ends on the edge of its boxes, in its own direction.
        for (line, l) in d.lines.iter().zip(&links) {
            for (point, v) in [(line[0], l.from), (line[line.len() - 1], l.to)] {
                let b = d.boxes[v];
                let near = |r: Rect| point.0 >= r.x - 0.5 && point.0 <= r.x + r.w + 0.5 && point.1 >= r.y - 0.5 && point.1 <= r.y + r.h + 0.5;
                assert!(near(b), "{point:?} is not on {b:?}");
            }
        }
    }

    /// Two groups with nothing in common used to end far apart, with a hole in the middle.
    #[test]
    fn groups_without_lines_between_them_stay_close() {
        // The tables of a real project: accounts on one side, stock on the other.
        let shapes = [1, 4, 3, 4, 3, 1, 3, 2, 3, 5, 2, 3].map(|n| shape(150.0, 69.0 + 16.0 * f64::from(n)));
        let links = [(2, 0), (2, 1), (3, 1), (3, 0), (4, 0), (7, 6), (8, 6), (8, 7), (8, 5), (10, 8), (10, 9), (11, 9)]
            .map(|(from, to)| Link { from, to, text: if (from, to) == (3, 0) { 84.0 } else { 0.0 } });
        let d = draw(&shapes, &links, 890.0, 560.0);
        assert_eq!(d.clashes, 0);
        let mut across: Vec<_> = d.boxes.iter().map(|b| (b.x, b.x + b.w)).collect();
        across.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut end, mut hole) = (across[0].1, 0.0_f64);
        for (from, to) in across {
            hole = hole.max(from - end);
            end = end.max(to);
        }
        // The widest space left is the one of a text between two columns.
        assert!(hole < 160.0, "a hole of {hole}");
        for (i, a) in d.boxes.iter().enumerate() {
            assert!(d.boxes[i + 1..].iter().all(|b| !a.meets(b)));
        }
    }

    #[test]
    fn loops_on_one_box_are_told_apart() {
        let links: Vec<_> = (0..17).map(|_| link(0, 0)).chain([link(0, 1)]).collect();
        let d = draw(&[shape(100.0, 40.0); 2], &links, 1400.0, 720.0);
        let mut tops: Vec<_> = d.lines[..17].iter().map(|line| (line[1].1 * 10.0) as i64).collect();
        tops.sort_unstable();
        tops.dedup();
        assert_eq!(tops.len(), 17);
    }

    #[test]
    fn a_text_or_a_line_on_top_of_something_counts() {
        let links = [Link { from: 0, to: 1, text: 30.0 }];
        let boxes = vec![Rect { x: 0.0, y: 0.0, w: 50.0, h: 50.0 }, Rect { x: 200.0, y: 0.0, w: 50.0, h: 50.0 }, Rect { x: 100.0, y: 0.0, w: 50.0, h: 50.0 }];
        let through = settle(boxes.clone(), vec![vec![(50.0, 25.0), (200.0, 25.0)]], vec![Some((75.0, 20.0))], &links);
        assert_eq!(through.clashes, 1);
        let moved = settle(boxes.clone(), vec![vec![(50.0, 25.0), (100.0, 25.0)]], vec![Some((125.0, 20.0))], &links);
        assert_eq!(moved.clashes, 0, "the text moved to a free place");
        let covered = settle(boxes, vec![vec![(50.0, 25.0), (60.0, 25.0)]], vec![Some((125.0, 20.0))], &links);
        assert_eq!(covered.clashes, 1, "no free place along so short a line");
        let line = vec![(60.0, 25.0), (190.0, 25.0)];
        let wall = Rect { x: 40.0, y: -200.0, w: 170.0, h: 500.0 };
        let stuck = settle(vec![wall], vec![line], vec![Some((125.0, 20.0))], &links);
        assert_eq!(stuck.clashes, 2, "the line and its text are over the box");
    }

    /// Tangled graphs at the limits of the format: never a crash, and few with something on top.
    #[test]
    fn random_graphs_are_mostly_clear() {
        let mut state = 7u32;
        let mut next = |most: u32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) % most
        };
        let mut tangled = 0;
        for _ in 0..150 {
            let count = 2 + next(11) as usize;
            let shapes: Vec<_> = (0..count).map(|_| shape(96.0 + f64::from(next(150)), 40.0 + f64::from(next(100)))).collect();
            let edges = (count + next(5) as usize).min(18);
            let links: Vec<_> = (0..edges).map(|_| Link { from: next(count as u32) as usize, to: next(count as u32) as usize, text: f64::from(next(150)) }).collect();
            let d = draw(&shapes, &links, 1400.0, 720.0);
            assert!(d.width.is_finite() && d.height.is_finite());
            tangled += usize::from(d.clashes > 0);
        }
        assert!(tangled <= 8, "{tangled} of 150");
    }
}
