//! A project as a map: its files by feature and layer, and how they are connected. Everything
//! comes from the disk, with no model and no network.
mod classify;
mod links;
pub mod scene;
mod shape;
pub mod tree;

pub use super::git::{Change, Since};
pub use links::Flow;
use super::{Files, GitError, Project, Scan, git};
use nix::port::fs::MetadataExt;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

/// Screen, entry, application, domain and data.
pub const LAYERS: u8 = 5;
/// Tests and documents: in a feature, but in no layer.
pub const REST: u8 = 5;
/// More than this is not a project to look at in one drawing.
const MOST_FILES: usize = 12_000;
/// A longer file is generated or is data: it is on the map without its text.
const LONGEST: usize = 256 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Zone {
    Web,
    Server,
    /// Outside the program: documents, scripts, configuration.
    Aside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GroupKind {
    Feature,
    Shared,
    Documents,
    Tests,
    Root,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub kind: GroupKind,
    /// Empty for the kinds that have a name of their own.
    pub name: String,
}

pub struct File {
    pub path: String,
    pub group: usize,
    pub kind: GroupKind,
    pub layer: Option<u8>,
    pub zone: Zone,
    /// The group of the box it is in: its own, but for the tests and documents of a feature.
    pub home: usize,
    pub topic: String,
    /// Only ties the others together.
    pub assembly: bool,
    pub text: Option<Arc<str>>,
    /// The text to look in, lowercase.
    lower: Option<Arc<str>>,
    pub change: Option<Change>,
    pub tables: Vec<String>,
}

impl File {
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// In one of the five layers of a feature.
    pub fn placed(&self) -> bool {
        self.kind == GroupKind::Feature && self.layer.is_some_and(|l| l < LAYERS)
    }

    /// `query` in lowercase.
    pub fn matches(&self, query: &str) -> bool {
        self.path.to_lowercase().contains(query) || self.lower.as_ref().is_some_and(|t| t.contains(query))
    }
}

/// A group on one side of the program: a box of the map.
#[derive(Clone, Debug)]
pub struct Node {
    pub zone: Zone,
    pub group: usize,
    pub files: Vec<usize>,
}

#[derive(Default)]
pub struct Map {
    pub name: String,
    pub files: Vec<File>,
    pub groups: Vec<Group>,
    pub nodes: Vec<Node>,
    /// Who uses whom, file by file, without tests and without what only ties others together.
    pub pairs: Vec<(usize, usize)>,
    pub flows: Vec<Flow>,
    /// The commit the changes are counted from.
    pub base: Option<String>,
    /// Some files were too many to be read.
    pub limited: bool,
    from: Vec<Vec<usize>>,
    to: Vec<Vec<usize>>,
    shape: shape::Shape,
}

/// What a request goes through.
#[derive(Clone, Debug, Default)]
pub struct Trail {
    pub start: Vec<usize>,
    pub files: BTreeSet<usize>,
    pub steps: BTreeSet<(usize, usize)>,
    /// Files of other features where it also goes.
    pub outside: BTreeSet<usize>,
}

/// What some files use, and what uses them.
#[derive(Clone, Debug, Default)]
pub struct Relations {
    pub own: BTreeSet<usize>,
    pub uses: BTreeSet<usize>,
    pub used_by: BTreeSet<usize>,
    pub pairs: Vec<(usize, usize)>,
}

impl Relations {
    pub fn has(&self, file: usize) -> bool {
        self.uses.contains(&file) || self.used_by.contains(&file)
    }
}

/// Tells whether anything the map is made of changed.
pub type Stamp = u64;

fn stamp(root: &Path, working: &git::Working) -> Stamp {
    let mut hash = DefaultHasher::new();
    working.base.hash(&mut hash);
    working.files.hash(&mut hash);
    for (path, change) in &working.changes { (path, change).hash(&mut hash) }
    for path in &working.files {
        if let Ok(meta) = nix::port::fs::lmeta(root.join(path)) {
            (meta.len(), meta.mtime(), meta.mtime_nsec()).hash(&mut hash);
        }
    }
    hash.finish()
}

/// Reads the project, unless it is still as `before`.
pub fn read(project: &Project, since: Since, before: Option<Stamp>, cancelled: &dyn Fn() -> bool) -> Result<Option<(Map, Stamp)>, GitError> {
    let scan = Scan::wide(cancelled);
    let root = &project.root;
    let mut working = git::working(root, since, &scan)?;
    // A name with control characters could not be written in a terminal.
    working.files.retain(|p| !p.chars().any(char::is_control));
    let limited = working.files.len() > MOST_FILES;
    working.files.truncate(MOST_FILES);
    let now = stamp(root, &working);
    if before == Some(now) {
        return Ok(None);
    }
    let mut disk = Files::new(root);
    let mut texts = Vec::with_capacity(working.files.len());
    for path in &working.files {
        scan.check()?;
        let small = root.join(path).symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= LONGEST as u64);
        let secret = path.to_lowercase().split('/').any(|part| part.starts_with(".env"));
        texts.push(if small && !secret { disk.text(Path::new(path)).filter(|t| !t.contains('\0')) } else { None });
    }
    // What was deleted and not committed is not on the disk to be opened.
    let name = root.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let entries = working.files.into_iter().zip(texts).filter(|(path, text)| text.is_some() || root.join(path).symlink_metadata().is_ok()).collect();
    let mut map = Map::new(name, entries);
    for file in &mut map.files { file.change = working.changes.get(&file.path).copied() }
    map.base = working.base;
    map.limited = limited || disk.limited;
    Ok(Some((map, now)))
}

/// The changed lines of a file since the commit the map was compared with. Git opens the file by
/// its name, and by then it may be a link to another place: only lines of `text`, which was read
/// inside the project, are given.
pub fn difference(project: &Project, base: &str, path: &str, text: &str) -> Result<String, GitError> {
    let diff = git::difference(&project.root, base, path, &Scan::wide(&|| false))?;
    let lines: Vec<&str> = text.lines().collect();
    let ours = compared(&diff).iter().all(|c| c.number.is_none_or(|n| n.checked_sub(1).and_then(|n| lines.get(n)) == Some(&c.text)));
    if ours { Ok(diff) } else { Err(GitError::Untrusted) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Same,
    Added,
    Removed,
    /// Some lines that did not change are not shown here.
    Gap,
}

/// A line of a comparison, with its number in the file as it is now.
#[derive(Debug, PartialEq, Eq)]
pub struct Compared<'a> {
    pub side: Side,
    pub number: Option<usize>,
    pub text: &'a str,
}

/// The lines of what git compared.
pub fn compared(diff: &str) -> Vec<Compared<'_>> {
    let mut out = Vec::new();
    let mut number = None;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("@@ ") {
            number = rest.split('+').nth(1).and_then(|r| r.split([',', ' ']).next()?.parse::<usize>().ok());
            out.push(Compared { side: Side::Gap, number: None, text: "" });
            continue;
        }
        let (Some(at), Some(kind)) = (number.as_mut(), line.chars().next()) else { continue };
        let side = match kind { '+' => Side::Added, '-' => Side::Removed, ' ' => Side::Same, _ => continue };
        out.push(Compared { side, number: (side != Side::Removed).then_some(*at), text: &line[1..] });
        *at += usize::from(side != Side::Removed);
    }
    out
}

impl Map {
    pub fn new(name: String, entries: Vec<(String, Option<String>)>) -> Self {
        let (paths, texts): (Vec<String>, Vec<Option<String>>) = entries.into_iter().unzip();
        let placed = classify::place(&paths);
        let mut groups: Vec<Group> = Vec::new();
        let mut known: HashMap<(GroupKind, String), usize> = HashMap::new();
        let mut files: Vec<File> = paths.into_iter().zip(texts).zip(placed).map(|((path, text), at)| {
            let mut number = |group: &(GroupKind, String)| *known.entry(group.clone()).or_insert_with(|| {
                groups.push(Group { kind: group.0, name: group.1.clone() });
                groups.len() - 1
            });
            let (group, home) = (number(&at.group), number(&at.home));
            let lower = text.as_ref().map(|t| Arc::from(t.to_lowercase()));
            File { path, group, kind: at.group.0, layer: at.layer, zone: at.zone, home, topic: at.topic, assembly: at.assembly, text: text.map(Arc::from), lower, change: None, tables: Vec::new() }
        }).collect();
        let links = links::read(&files);
        for (file, tables) in files.iter_mut().zip(links.tables) { file.tables = tables }
        let mut nodes: Vec<Node> = Vec::new();
        let mut at: HashMap<(Zone, usize), usize> = HashMap::new();
        for (i, file) in files.iter().enumerate() {
            let node = *at.entry((file.zone, file.home)).or_insert_with(|| {
                nodes.push(Node { zone: file.zone, group: file.home, files: Vec::new() });
                nodes.len() - 1
            });
            nodes[node].files.push(i);
        }
        let mut pairs: BTreeSet<(usize, usize)> = links.pairs.iter().copied().collect();
        for flow in &links.flows {
            pairs.insert((flow.from, flow.to));
            pairs.extend(flow.via.iter().map(|via| (flow.to, *via)));
        }
        let pairs: Vec<_> = pairs.into_iter().filter(|(a, b)| a != b && !files[*a].assembly && !files[*b].assembly && files[*b].layer != Some(REST)).collect();
        let (mut from, mut to) = (vec![Vec::new(); files.len()], vec![Vec::new(); files.len()]);
        for (i, flow) in links.flows.iter().enumerate() {
            from[flow.from].push(i);
            to[flow.to].push(i);
        }
        let mut map = Self { name, files, groups, nodes, pairs, flows: links.flows, from, to, ..Default::default() };
        map.shape = shape::Shape::new(&map);
        map
    }

    pub fn node(&self, zone: Zone, group: usize) -> Option<&Node> {
        self.nodes.iter().find(|n| n.zone == zone && n.group == group)
    }

    pub fn file(&self, path: &str) -> Option<usize> {
        self.files.binary_search_by(|f| f.path.as_str().cmp(path)).ok()
    }

    /// The files of a folder, `path` ending in `/`.
    pub fn inside(&self, path: &str) -> std::ops::Range<usize> {
        let start = self.files.partition_point(|f| f.path.as_str() < path);
        start..start + self.files[start..].partition_point(|f| f.path.starts_with(path))
    }

    /// Whether there are features with layers to show as columns.
    pub fn layered(&self) -> bool {
        self.files.iter().any(File::placed)
    }

    /// Follows `start` down to the data. A topic goes down from its screens; a file also looks for
    /// who gets to it.
    pub fn trail(&self, start: Vec<usize>, topic: bool) -> Trail {
        let mut trail = Trail { files: start.iter().copied().collect(), ..Default::default() };
        let Some(group) = start.first().map(|i| self.files[*i].group) else { return trail };
        let screens: Vec<usize> = start.iter().copied().filter(|i| topic && self.files[*i].layer == Some(0)).collect();
        if screens.is_empty() {
            let mut up = Vec::new();
            for i in &start {
                if self.files[*i].layer == Some(1) {
                    for flow in self.to[*i].iter().map(|f| &self.flows[*f]).filter(|f| self.files[f.from].group == group) {
                        trail.steps.insert((flow.from, flow.to));
                        trail.files.insert(flow.from);
                    }
                } else {
                    up.push(*i);
                }
            }
            while let Some(i) = up.pop() {
                for flow in self.to[i].iter().map(|f| &self.flows[*f]).filter(|f| !f.http && self.files[f.from].group == group) {
                    let from = flow.from;
                    trail.steps.insert((from, i));
                    let new = trail.files.insert(from);
                    if self.files[from].layer == Some(1) {
                        for call in self.to[from].iter().map(|f| &self.flows[*f]).filter(|c| c.http && c.via.contains(&i) && self.files[c.from].group == group) {
                            trail.steps.insert((call.from, from));
                            trail.files.insert(call.from);
                        }
                    } else if new {
                        up.push(from);
                    }
                }
            }
        }
        let mut down = if screens.is_empty() { start.clone() } else { screens };
        let mut seen = HashSet::new();
        while let Some(i) = down.pop() {
            if !seen.insert(i) { continue }
            for flow in self.from[i].iter().map(|f| &self.flows[*f]) {
                if self.files[flow.to].group != group { trail.outside.insert(flow.to); continue }
                trail.steps.insert((i, flow.to));
                trail.files.insert(flow.to);
                if flow.http {
                    for via in &flow.via {
                        trail.steps.insert((flow.to, *via));
                        if self.files[*via].group != group { trail.outside.insert(*via); continue }
                        trail.files.insert(*via);
                        down.push(*via);
                    }
                } else if self.files[i].layer.is_some_and(|l| l > 0) {
                    down.push(flow.to);
                }
            }
        }
        trail.start = start;
        trail
    }

    /// Direct relations of some files with the rest. A test only counts when it is one of them.
    pub fn relations(&self, own: BTreeSet<usize>) -> Relations {
        let mut out = Relations { own, ..Default::default() };
        for (a, b) in &self.pairs {
            let (x, y) = (out.own.contains(a), out.own.contains(b));
            if x == y || (self.files[*a].layer == Some(REST) && !x) { continue }
            out.pairs.push((*a, *b));
            if x { out.uses.insert(*b); } else { out.used_by.insert(*a); }
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A small shop with two features, in the layers of a hexagonal service.
    pub(crate) fn shop() -> Map {
        let nest = |base: &str, kind: &str, from: &str| format!("import {{ {kind} }} from '{from}';\n@Controller('v1/{base}')\nexport class C {{ constructor(private readonly s: {kind}) {{}}\n @Get()\n list() {{ return this.s.list() }}\n @Post(':id/close')\n close() {{ return this.s.close() }} }}");
        let mut entries = vec![
            ("apps/web/src/shell/App.tsx", "import { Orders } from '../modulos/ventas/Orders';\nimport { Items } from '../modulos/stock/Items';".into()),
            ("apps/web/src/api/client.ts", "export const get = (u: string) => fetch(u);".into()),
            ("apps/web/src/modulos/ventas/Orders.tsx", "import { get } from '../../api/client';\nimport { closeOrder } from './orders-api';\nget('/v1/orders');".into()),
            ("apps/web/src/modulos/ventas/orders-api.ts", "export const closeOrder = (id: string) => api.post(`/v1/orders/${id}/close`);\nexport const other = () => api.get('/v1/nothing');".into()),
            ("apps/web/src/modulos/stock/Items.tsx", "import { get } from '../../api/client';\nget('/v1/items');".into()),
            ("apps/api/src/app.module.ts", "import './modules/ventas/ventas.module.js';".into()),
            ("apps/api/src/common/clock.ts", "export const now = () => 1;".into()),
            ("apps/api/src/modules/ventas/ventas.module.ts", "import { C } from './http/orders.controller.js';".into()),
            ("apps/api/src/modules/ventas/http/orders.controller.ts", nest("orders", "Orders", "../application/orders.js")),
            ("apps/api/src/modules/ventas/application/orders.ts", "import { total } from '../domain/orders.js';\nimport { now } from '../../../common/clock.js';\nimport type { Stock } from '../../stock/contract/stock.js';\nexport interface OrdersStore { all(): void }\nexport class Orders { list() {} close() {} }".into()),
            ("apps/api/src/modules/ventas/domain/orders.ts", "export const total = 1;".into()),
            ("apps/api/src/modules/ventas/infrastructure/orders.pg.ts", "import type { OrdersStore } from '../application/orders.js';\nexport class PgOrders implements OrdersStore { all() { return sql`select * from sales.orders` } }".into()),
            ("apps/api/src/modules/stock/http/items.controller.ts", nest("items", "Items", "../application/items.js")),
            ("apps/api/src/modules/stock/application/items.ts", "import { Row } from '../infrastructure/items.pg.js';\nexport class Items { list() {} close() {} }".into()),
            ("apps/api/src/modules/stock/contract/stock.ts", "export interface Stock {}".into()),
            ("apps/api/src/modules/stock/infrastructure/items.pg.ts", "export class Row {} // from stock.items".into()),
            ("apps/api/migrations/0001_ventas.sql", "CREATE TABLE IF NOT EXISTS sales.orders (id int);".into()),
            ("apps/api/test/ventas.test.ts", "import { Orders } from '../src/modules/ventas/application/orders.js';".into()),
            ("docs/start.md", "# Start".into()),
            ("package.json", "{}".into()),
        ];
        entries.sort_by(|a: &(&str, String), b| a.0.cmp(b.0));
        Map::new("shop".into(), entries.into_iter().map(|(p, t)| (p.to_owned(), Some(t))).collect())
    }

    fn names(map: &Map, files: impl IntoIterator<Item = usize>) -> Vec<String> {
        files.into_iter().map(|i| map.files[i].path.replace("apps/", "").replace("src/", "")).collect()
    }

    #[test]
    fn a_request_is_followed_from_the_screen_to_the_table() {
        let map = shop();
        let at = |p: &str| map.file(p).unwrap_or_else(|| panic!("{p}"));
        let screen = at("apps/web/src/modulos/ventas/Orders.tsx");
        let trail = map.trail(vec![screen], false);
        assert_eq!(names(&map, trail.files.iter().copied()), [
            "api/migrations/0001_ventas.sql", "api/modules/ventas/application/orders.ts", "api/modules/ventas/domain/orders.ts",
            "api/modules/ventas/http/orders.controller.ts", "api/modules/ventas/infrastructure/orders.pg.ts",
            "web/modulos/ventas/Orders.tsx", "web/modulos/ventas/orders-api.ts",
        ]);
        let store = at("apps/api/src/modules/ventas/infrastructure/orders.pg.ts");
        assert_eq!(map.files[store].tables, ["sales.orders"]);
        // From the other end the same screen is found; the other feature is not.
        let back = map.trail(vec![store], false);
        assert!(back.files.contains(&screen));
        assert!(!names(&map, back.files).iter().any(|n| n.contains("stock")));
    }

    #[test]
    fn a_folder_knows_what_it_uses_and_who_uses_it() {
        let map = shop();
        let r = map.relations(map.inside("apps/api/src/modules/ventas/application/").collect());
        assert_eq!(names(&map, r.uses.clone()), ["api/common/clock.ts", "api/modules/stock/contract/stock.ts", "api/modules/ventas/domain/orders.ts", "api/modules/ventas/infrastructure/orders.pg.ts"]);
        // Neither the test nor what puts the service together.
        assert_eq!(names(&map, r.used_by.clone()), ["api/modules/ventas/http/orders.controller.ts", "api/modules/ventas/infrastructure/orders.pg.ts"]);
        assert_eq!(names(&map, map.relations(map.inside("apps/api/test/").collect()).uses), ["api/modules/ventas/application/orders.ts"]);
        assert!(map.relations(map.inside("docs/").collect()).pairs.is_empty());
    }

    #[test]
    fn a_comparison_keeps_the_numbers_of_the_file() {
        let diff = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -3,3 +3,3 @@ fn\n a\n--- old\n+++ new\n b\n\\ No newline at end of file\n";
        let seen: Vec<_> = compared(diff).into_iter().map(|c| (c.side, c.number, c.text)).collect();
        assert_eq!(seen, [(Side::Gap, None, ""), (Side::Same, Some(3), "a"), (Side::Removed, None, "-- old"), (Side::Added, Some(4), "++ new"), (Side::Same, Some(5), "b")]);
    }

    #[test]
    fn a_project_is_read_with_its_changes() {
        let dir = std::env::temp_dir().join(format!("wyss-map-{}", std::process::id()));
        let git = |args: &[&str]| {
            let done = std::process::Command::new("git").arg("-C").arg(&dir).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
            assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        };
        std::fs::create_dir_all(dir.join("src")).unwrap();
        git(&["init", "-q"]);
        for (name, text) in [("src/a.ts", "import './b';\n"), ("src/b.ts", "one\n"), (".env", "KEY=1\n"), (".ENV.local", "KEY=2\n"), ("gone.ts", "x\n")] { std::fs::write(dir.join(name), text).unwrap(); }
        git(&["add", "-f", "."]);
        git(&["commit", "-q", "-m", "x"]);
        std::fs::write(dir.join("src/b.ts"), "one\ntwo\n").unwrap();
        std::fs::write(dir.join("src/new.ts"), "x\n").unwrap();
        std::fs::remove_file(dir.join("gone.ts")).unwrap();
        let project = Project { root: dir.clone(), has_git: true };
        let (map, stamp) = read(&project, Since::Head, None, &|| false).unwrap().unwrap();
        let change = |p: &str| map.files[map.file(p).unwrap()].change;
        assert_eq!(change("src/b.ts"), Some(Change { added: 1, removed: 0, new: false }));
        assert!(change("src/new.ts").unwrap().new);
        assert_eq!((change("src/a.ts"), map.file("gone.ts")), (None, None));
        // What is in there is not for the screen.
        // The reader and the search only have this text, and without it nothing is compared.
        for secret in [".env", ".ENV.local"] { assert!(map.files[map.file(secret).unwrap()].text.is_none()); }
        assert!(read(&project, Since::Head, Some(stamp), &|| false).unwrap().is_none());
        let b = map.files[map.file("src/b.ts").unwrap()].text.clone().unwrap();
        let base = map.base.clone().unwrap();
        // It became a link to something outside after it was read.
        let outside = dir.with_extension("outside");
        std::fs::write(&outside, "secret\n").unwrap();
        std::fs::rename(dir.join("src/b.ts"), dir.join("src/kept")).unwrap();
        std::fs::copy(&outside, dir.join("src/b.ts")).unwrap();
        assert!(difference(&project, &base, "src/b.ts", &b).is_err());
        std::fs::remove_file(&outside).unwrap();
        std::fs::rename(dir.join("src/kept"), dir.join("src/b.ts")).unwrap();
        let diff = difference(&project, &base, "src/b.ts", &b).unwrap();
        assert_eq!(compared(&diff).last().unwrap(), &Compared { side: Side::Added, number: Some(2), text: "two" });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_is_new_is_new_in_a_young_project_too() {
        let dir = std::env::temp_dir().join(format!("wyss-map-young-{}", std::process::id()));
        let git = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output().unwrap().status.success());
        std::fs::create_dir_all(&dir).unwrap();
        git(&["init", "-q"]);
        std::fs::write(dir.join("a.rs"), "one\n").unwrap();
        git(&["add", "."]);
        let project = Project { root: dir.clone(), has_git: true };
        let change = |since| read(&project, since, None, &|| false).unwrap().unwrap().0.files[0].change;
        let new = Some(Change { added: 1, removed: 0, new: true });
        assert_eq!(change(Since::Head), new);
        git(&["commit", "-q", "-m", "x"]);
        assert_eq!((change(Since::Moment(1_000_000_000)), change(Since::Head)), (new, None));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn links(entries: &[(&str, &str)]) -> Vec<String> {
        let mut entries: Vec<_> = entries.iter().map(|(p, t)| (p.to_string(), Some(t.to_string()))).collect();
        entries.sort();
        let map = Map::new("x".into(), entries);
        map.pairs.iter().map(|(a, b)| format!("{} > {}", map.files[*a].path, map.files[*b].path)).collect()
    }

    #[test]
    fn rust_paths_become_links() {
        assert_eq!(links(&[
            ("Cargo.toml", "[package]\nname = \"my-app\""),
            ("src/lib.rs", "pub mod host; pub mod store;"),
            ("src/host/mod.rs", "mod core;\nuse crate::store::{self, Row};"),
            ("src/host/core.rs", "use super::Host;\nuse crate::{store::Row, host};\n#[cfg(test)]\nmod tests { use super::*; }"),
            ("src/store.rs", "pub struct Row; // supercrate::host is not a path"),
            ("src/bin/app/main.rs", "mod view;"),
            ("src/bin/app/view.rs", "use my_app::host::core::Host;\nuse super::nothing;"),
        ]), ["src/bin/app/view.rs > src/host/core.rs", "src/host/core.rs > src/host/mod.rs", "src/host/core.rs > src/store.rs", "src/host/mod.rs > src/store.rs"]);
    }

    #[test]
    fn python_imports_and_routes_become_links() {
        assert_eq!(links(&[
            ("api/src/app/modules/ventas/entrada/rutas.py", "from ..aplicacion import (\n    pedidos,\n)\nrouter = APIRouter(prefix=\"/pedidos\")\n@router.get(\"/{id}\")\ndef uno(): ..."),
            ("api/src/app/modules/ventas/aplicacion/pedidos.py", "import app.common.reloj as r\nimport os"),
            ("api/src/app/common/reloj.py", ""),
            ("web/src/features/ventas/Pedido.tsx", "api.get(`/api/v1/pedidos/${id}`); api.post(`/pedidos/${id}`)"),
            ("web/src/features/ventas/Otra.tsx", "api.delete(`/pedidos/${id}`)"),
        ]), [
            "api/src/app/modules/ventas/aplicacion/pedidos.py > api/src/app/common/reloj.py",
            "api/src/app/modules/ventas/entrada/rutas.py > api/src/app/modules/ventas/aplicacion/pedidos.py",
            "web/src/features/ventas/Pedido.tsx > api/src/app/modules/ventas/entrada/rutas.py",
        ]);
    }
}
