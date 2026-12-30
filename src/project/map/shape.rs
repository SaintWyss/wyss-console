//! Where the boxes of a side go when all are closed: in rows, each one under what uses it. A line
//! that goes over several rows has a place kept in each one, so it goes down straight.
use super::{GroupKind, Map, REST, Zone};
use std::collections::{BTreeSet, HashMap};

/// What does not change with what is chosen.
#[derive(Default)]
pub(super) struct Shape {
    /// Nodes of each side, by row.
    pub rows: [Vec<Vec<usize>>; 2],
    /// The links between nodes of a side that no other two say.
    pub links: Vec<(usize, usize)>,
    /// Features whose screens call their own service.
    pub calls: Vec<usize>,
}

pub(super) const SIDES: [Zone; 2] = [Zone::Web, Zone::Server];

impl Shape {
    pub fn new(map: &Map) -> Self {
        let place: HashMap<(Zone, usize), usize> = map.nodes.iter().enumerate().map(|(i, n)| ((n.zone, n.group), i)).collect();
        let node = |file: usize| place.get(&(map.files[file].zone, map.files[file].home)).copied();
        let mut out: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); map.nodes.len()];
        for (a, b) in map.pairs.iter().filter(|(a, _)| map.files[*a].layer != Some(REST)) {
            if let (Some(a), Some(b)) = (node(*a), node(*b))
                && a != b && map.nodes[a].zone == map.nodes[b].zone
            {
                out[a].insert(b);
            }
        }
        let mut shape = Self::default();
        for (side, zone) in SIDES.into_iter().enumerate() {
            let mut all: Vec<usize> = (0..map.nodes.len()).filter(|n| map.nodes[*n].zone == zone).collect();
            let into = |n: usize| out.iter().filter(|o| o.contains(&n)).count();
            // The ones that use the most and are used the least go first.
            let weight = |n: usize| {
                let (o, i) = (out[n].len() as f64, into(n) as f64);
                if o + i > 0.0 { (o - i) / (o + i) } else { -2.0 }
            };
            all.sort_by(|a, b| weight(*b).total_cmp(&weight(*a)).then(out[*b].len().cmp(&out[*a].len())));
            let at: HashMap<usize, usize> = all.iter().enumerate().map(|(i, n)| (*n, i)).collect();
            let below = |n: usize| out[n].iter().copied().filter(|m| at[m] > at[&n]).collect::<Vec<_>>();
            let mut row: HashMap<usize, usize> = all.iter().map(|n| (*n, 0)).collect();
            for n in &all {
                for m in below(*n) { row.insert(m, row[&m].max(row[n] + 1)); }
            }
            let mut reach: HashMap<usize, BTreeSet<usize>> = HashMap::new();
            for n in all.iter().rev() {
                let direct = below(*n);
                let far: BTreeSet<usize> = direct.iter().flat_map(|m| reach[m].iter().copied()).collect();
                shape.links.extend(direct.iter().filter(|m| !far.contains(m)).map(|m| (*n, *m)));
                reach.insert(*n, far.into_iter().chain(direct).collect());
            }
            // What nothing of this side uses or is used by goes last, in its own rows.
            let (loose, tied): (Vec<usize>, Vec<usize>) = all.into_iter().partition(|n| out[*n].is_empty() && into(*n) == 0);
            let rows = &mut shape.rows[side];
            for n in tied {
                let r = row[&n];
                if rows.len() <= r { rows.resize(r + 1, Vec::new()) }
                rows[r].push(n);
            }
            rows.extend(loose.chunks(6).map(<[usize]>::to_vec));
        }
        let calls: BTreeSet<usize> = map.flows.iter().filter(|f| f.http && map.files[f.from].group == map.files[f.to].group && map.files[f.from].kind == GroupKind::Feature)
            .map(|f| map.files[f.from].group).collect();
        shape.calls = calls.into_iter().collect();
        shape
    }
}

pub(super) struct Slot {
    pub node: Option<usize>,
    pub x: f64,
    pub w: f64,
    up: Vec<usize>,
    down: Vec<usize>,
    /// Its place in the row, from 0 to 1.
    at: f64,
}

pub(super) struct Rows {
    pub slots: Vec<Slot>,
    pub rows: Vec<Vec<usize>>,
    /// Each link and the slots it goes through.
    pub links: Vec<((usize, usize), Vec<usize>)>,
    pub width: f64,
}

const GAP: f64 = 20.0;
/// How much the middle pulls.
const CENTER: f64 = 0.15;

impl Rows {
    pub fn new(shape: &Shape, side: usize, width: &dyn Fn(usize) -> f64) -> Self {
        let mut slots: Vec<Slot> = Vec::new();
        let mut new = |node: Option<usize>, w: f64| {
            slots.push(Slot { node, x: 0.0, w, up: Vec::new(), down: Vec::new(), at: 0.0 });
            slots.len() - 1
        };
        let mut place = HashMap::new();
        let mut rows: Vec<Vec<usize>> = shape.rows[side].iter().enumerate().map(|(r, nodes)| {
            nodes.iter().map(|n| { let s = new(Some(*n), width(*n)); place.insert(*n, (s, r)); s }).collect()
        }).collect();
        let mut links = Vec::new();
        // ponytail: with more lines than anybody can follow they go straight, behind what is there.
        let bends = shape.links.len() <= 1000;
        for link in &shape.links {
            let (Some((a, ra)), Some((b, rb))) = (place.get(&link.0), place.get(&link.1)) else { continue };
            let mut through = vec![*a];
            for row in rows[ra + 1..*rb].iter_mut().filter(|_| bends) {
                let kept = new(None, 8.0);
                row.push(kept);
                through.push(kept);
            }
            through.push(*b);
            links.push((*link, through));
        }
        for (_, through) in &links {
            for pair in through.windows(2) {
                slots[pair[0]].down.push(pair[1]);
                slots[pair[1]].up.push(pair[0]);
            }
        }
        let mut out = Self { slots, rows, links, width: 0.0 };
        out.order();
        out.settle();
        out
    }

    fn number(&mut self, row: usize) {
        let last = self.rows[row].len().saturating_sub(1).max(1) as f64;
        for (i, slot) in self.rows[row].iter().enumerate() { self.slots[*slot].at = i as f64 / last }
    }

    fn crossings(&self) -> usize {
        self.rows.windows(2).map(|pair| {
            let place: HashMap<usize, usize> = pair[1].iter().enumerate().map(|(i, s)| (*s, i)).collect();
            let ends: Vec<(usize, usize)> = pair[0].iter().enumerate().flat_map(|(i, s)| self.slots[*s].down.iter().filter_map(|d| Some((i, *place.get(d)?))).collect::<Vec<_>>()).collect();
            // How many of the ones before end further: counted in a tree of sums, not pair by pair.
            let mut ends = ends;
            ends.sort_unstable();
            let mut sums = vec![0usize; pair[1].len() + 1];
            ends.iter().enumerate().map(|(before, (_, end))| {
                let (mut near, mut at) = (0, end + 1);
                while at > 0 { near += sums[at]; at &= at - 1 }
                at = end + 1;
                while at < sums.len() { sums[at] += 1; at += at & at.wrapping_neg() }
                before - near
            }).sum::<usize>()
        }).sum()
    }

    /// Each one near the middle of its neighbors, back and forth; the order with fewer crossings stays.
    fn order(&mut self) {
        for row in 0..self.rows.len() { self.number(row) }
        let mut best = (usize::MAX, self.rows.clone());
        for turn in 0..16 {
            let down = turn % 2 == 0;
            for i in 0..self.rows.len() {
                let row = if down { i } else { self.rows.len() - 1 - i };
                let middle = |s: &usize| {
                    let slot = &self.slots[*s];
                    let near = if down { &slot.up } else { &slot.down };
                    if near.is_empty() { slot.at } else { near.iter().map(|n| self.slots[*n].at).sum::<f64>() / near.len() as f64 }
                };
                let mut sorted: Vec<(f64, usize)> = self.rows[row].iter().map(|s| (middle(s), *s)).collect();
                sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
                self.rows[row] = sorted.into_iter().map(|(_, s)| s).collect();
                self.number(row);
            }
            let crossings = self.crossings();
            if crossings < best.0 { best = (crossings, self.rows.clone()) }
        }
        self.rows = best.1;
    }

    /// Moves a row as near of its neighbors as it can without one box over another.
    fn pull(&mut self, row: usize, up: bool, down: bool) {
        struct Block { weight: f64, sum: f64, count: usize }
        let ids = self.rows[row].clone();
        let (mut offsets, mut offset) = (Vec::new(), 0.0);
        let mut blocks: Vec<Block> = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            let slot = &self.slots[*id];
            if i > 0 { offset += (self.slots[ids[i - 1]].w + slot.w) / 2.0 + GAP }
            offsets.push(offset);
            let (mut weight, mut sum) = (0.0, 0.0);
            for near in slot.up.iter().filter(|_| up).chain(slot.down.iter().filter(|_| down)) {
                let near = &self.slots[*near];
                // A line that goes on is the one that should be straight.
                let w = match (slot.node, near.node) { (None, None) => 12.0, (None, _) => 4.0, _ => 1.0 };
                weight += w;
                sum += w * near.x;
            }
            if weight == 0.0 { (weight, sum) = (0.3, 0.3 * slot.x) }
            // Without it, two parts that are not connected push each other away for ever.
            weight += CENTER;
            blocks.push(Block { weight, sum: sum - weight * offset, count: 1 });
            while let [.., a, b] = &blocks[..] && a.sum / a.weight > b.sum / b.weight {
                let b = blocks.pop().expect("two of them");
                let a = blocks.last_mut().expect("two of them");
                a.weight += b.weight;
                a.sum += b.sum;
                a.count += b.count;
            }
        }
        let places = blocks.iter().flat_map(|b| std::iter::repeat_n(b.sum / b.weight, b.count));
        for ((id, x), offset) in ids.iter().zip(places).zip(offsets) { self.slots[*id].x = x + offset }
    }

    fn settle(&mut self) {
        for row in &self.rows {
            let mut x = 0.0;
            for id in row {
                let slot = &mut self.slots[*id];
                slot.x = x + slot.w / 2.0;
                x += slot.w + GAP;
            }
            for id in row { self.slots[*id].x -= (x - GAP) / 2.0 }
        }
        for _ in 0..60 {
            for row in 0..self.rows.len() { self.pull(row, true, false) }
            for row in (0..self.rows.len()).rev() { self.pull(row, false, true) }
        }
        for _ in 0..10 {
            for row in 0..self.rows.len() { self.pull(row, true, true) }
        }
        let left = self.slots.iter().map(|s| s.x - s.w / 2.0).fold(f64::INFINITY, f64::min);
        let right = self.slots.iter().map(|s| s.x + s.w / 2.0).fold(f64::NEG_INFINITY, f64::max);
        if left.is_finite() {
            for slot in &mut self.slots { slot.x -= left }
            self.width = right - left;
        }
    }

    /// Where a line touches a box: spread along it, in the order of where they go.
    pub fn end(&self, slot: usize, other: usize, down: bool) -> f64 {
        let s = &self.slots[slot];
        if s.node.is_none() { return s.x }
        let mut near = if down { s.down.clone() } else { s.up.clone() };
        near.sort_by(|a, b| self.slots[*a].x.total_cmp(&self.slots[*b].x));
        let at = near.iter().position(|n| *n == other).unwrap_or(0) as f64;
        s.x + (at - (near.len() - 1) as f64 / 2.0) * ((s.w - 24.0) / near.len() as f64).min(16.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_that_are_not_connected_stay_together() {
        // The order of the first row is the opposite of the second.
        let shape = Shape { rows: [vec![vec![0, 1, 2, 3], vec![4, 5, 6]], Vec::new()], links: vec![(0, 6), (1, 5), (2, 4), (3, 5)], calls: Vec::new() };
        let rows = Rows::new(&shape, 0, &|_| 100.0);
        assert!(rows.width < 700.0, "{}", rows.width);
    }

    #[test]
    fn crossings_are_counted_and_many_links_do_not_stop_the_window() {
        let shape = |rows, links| Shape { rows: [rows, Vec::new()], links, calls: Vec::new() };
        let mut few = Rows::new(&shape(vec![vec![0, 1, 2], vec![3, 4, 5]], vec![(0, 5), (1, 4), (2, 3), (0, 3)]), 0, &|_| 100.0);
        few.rows = vec![vec![0, 1, 2], vec![3, 4, 5]];
        assert_eq!(few.crossings(), 3);
        let all = (0..200).flat_map(|a| (200..400).map(move |b| (a, b))).collect();
        let started = std::time::Instant::now();
        Rows::new(&shape(vec![(0..200).collect(), (200..400).collect()], all), 0, &|_| 100.0);
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }
}
