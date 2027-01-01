//! The technical report of a project: an agent hands over data, one chapter at a time, and nothing
//! is kept until its shape, its limits and every quotation hold. The window draws it.
use super::store::{atomic, hash, invalid, lock, open_cache, private_file};
use super::{Files, Project, Scan, bounded, git, open_relative};
use nix::fcntl::OFlag;
use nix::port::fd::AsRawFd;
use nix::port::ffi::OsStrExt;
use nix::unistd::{UnlinkatFlags, unlinkat};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// What an agent needs to know to write one.
const GUIDE: &str = include_str!("report_guide.md");
const LIMIT: usize = 64 << 10;
/// What is kept also carries the digest of each quoted file.
const STORED_LIMIT: usize = 256 << 10;
const SHOWN_ERRORS: usize = 25;
/// The reports directory and the one of each project belong to this user alone.
const PRIVATE: usize = 2;

/// In reading order.
pub const CHAPTERS: &[&str] = &[
    "overview",
    "architecture",
    "decisions",
    "classes",
    "sequences",
    "states",
    "api",
    "data",
    "design",
    "security",
    "risks",
];

/// A fragment of one line of a project file. The line number is always computed here.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Cite {
    pub file: String,
    pub text: String,
    #[serde(default)]
    pub line: usize,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Block {
    Text(Text),
    Table(Table),
    Graph(Graph),
    Sequence(Sequence),
    Api(Api),
    Colors(Colors),
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Text {
    pub title: String,
    #[serde(default)]
    pub paragraph: String,
    #[serde(default)]
    pub points: Vec<Point>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub text: String,
    #[serde(default)]
    pub cite: Option<Cite>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub title: String,
    pub columns: Vec<String>,
    pub rows: Vec<Row>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub cells: Vec<String>,
    #[serde(default)]
    pub cite: Option<Cite>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    pub title: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub detail: Vec<String>,
    #[serde(default)]
    pub attributes: Vec<String>,
    #[serde(default)]
    pub operations: Vec<String>,
    #[serde(default)]
    pub initial: bool,
    pub cite: Cite,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    Calls,
    Uses,
    Stores,
    Contains,
    Inherits,
    Transition,
    References,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub cite: Option<Cite>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Sequence {
    pub title: String,
    pub participants: Vec<String>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Step {
    Section(Section),
    Message(Message),
}

/// `alt …`, `loop …`: what the following messages belong to.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub section: String,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub from: String,
    pub to: String,
    pub text: String,
    #[serde(default)]
    pub reply: bool,
    #[serde(default)]
    pub cite: Option<Cite>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Api {
    pub title: String,
    #[serde(default)]
    pub protocol: Vec<Fact>,
    pub operations: Vec<Operation>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Fact {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub group: String,
    pub name: String,
    pub summary: String,
    #[serde(default)]
    pub parameters: Vec<String>,
    #[serde(default)]
    pub response: Vec<String>,
    #[serde(default)]
    pub errors: Vec<String>,
    pub cite: Cite,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Colors {
    pub title: String,
    pub colors: Vec<Color>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Color {
    pub name: String,
    pub value: String,
    pub cite: Cite,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    blocks: Vec<Block>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Chapter {
    pub name: String,
    root: PathBuf,
    pub head: Option<String>,
    pub written_at: u64,
    /// Digest of each quoted file when the chapter was written.
    pub files: BTreeMap<String, String>,
    pub blocks: Vec<Block>,
}

struct Check<'a> {
    files: Files<'a>,
    /// The quoted files that git shows; `None` outside git.
    listed: Option<BTreeSet<Vec<u8>>>,
    read: BTreeMap<String, Option<(String, Vec<u8>)>>,
    /// Off when reading a chapter back: the files may have changed since it was written.
    quotes: bool,
    errors: Vec<String>,
    cited: usize,
    uncited: usize,
}

/// Local settings hold secrets; their published examples do not.
fn secret(file: &str) -> bool {
    file.split(['/', '\\']).any(|part| {
        let part = part.to_ascii_lowercase();
        part == ".git"
            || part == ".env"
            || part.strip_prefix(".env.").is_some_and(|rest| {
                !["example", "sample", "template"].contains(&rest)
            })
    })
}

impl<'a> Check<'a> {
    fn new(root: &'a Path, listed: Option<BTreeSet<Vec<u8>>>, quotes: bool) -> Self {
        Self { files: Files::new(root), listed, read: BTreeMap::new(), quotes, errors: Vec::new(), cited: 0, uncited: 0 }
    }

    fn chapter(&mut self, name: &str, blocks: &mut [Block]) {
        if let Some(expected) = shape(name, blocks) {
            self.error(name, expected);
        }
        for (i, block) in blocks.iter_mut().enumerate() {
            self.block(&format!("block {}", i + 1), block);
        }
    }

    fn error(&mut self, at: &str, message: impl std::fmt::Display) {
        self.errors.push(format!("{at}: {message}"));
    }

    fn optional(&mut self, at: &str, value: &str, most: usize) {
        let length = value.chars().count();
        if length > most {
            self.error(at, format_args!("{length} characters, at most {most}"));
        }
        if value.chars().any(char::is_control) {
            self.error(at, "one line of plain text");
        }
    }

    fn text(&mut self, at: &str, value: &str, most: usize) {
        if value.trim().is_empty() {
            self.error(at, "text is missing");
        }
        self.optional(at, value, most);
    }

    fn count(&mut self, at: &str, found: usize, least: usize, most: usize) {
        if !(least..=most).contains(&found) {
            self.error(at, format_args!("{least} to {most} items, found {found}"));
        }
    }

    fn lines(&mut self, at: &str, values: &[String], items: usize, most: usize) {
        self.count(at, values.len(), 0, items);
        for value in values {
            self.text(at, value, most);
        }
    }

    fn maybe(&mut self, at: &str, cite: &mut Option<Cite>) {
        match cite {
            Some(cite) => self.cite(at, cite),
            None => self.uncited += 1,
        }
    }

    fn cite(&mut self, at: &str, cite: &mut Cite) {
        let control = |c: char| c.is_control() && c != '\t';
        if cite.text.trim().chars().count() < 4 || cite.text.contains(control) || cite.file.contains(char::is_control) {
            self.error(at, "quote one line of the file, 4 characters or more, without control characters");
            return;
        }
        if !self.quotes {
            return;
        }
        if !self.read.contains_key(&cite.file) {
            let allowed = !secret(&cite.file)
                && self.listed.as_ref().is_none_or(|l| l.contains(cite.file.as_bytes()));
            let found = allowed
                .then(|| self.files.read(Path::new(&cite.file)))
                .flatten()
                .map(|(data, _)| (hash(&data), data));
            self.read.insert(cite.file.clone(), found);
        }
        let Some((_, content)) = &self.read[&cite.file] else {
            let file = super::short(&cite.file);
            self.error(at, format_args!("cannot quote {file:?}: use a path from the project root, not ignored by git, up to 1 MiB"));
            return;
        };
        // Bytes, not text: a file in another encoding must not match a replacement character.
        let quoted = cite.text.as_bytes();
        match content.split(|b| *b == b'\n').position(|line| line.windows(quoted.len()).any(|w| w == quoted)) {
            Some(index) => {
                cite.line = index + 1;
                self.cited += 1;
            }
            None => {
                let (text, file) = (super::short(&cite.text), super::short(&cite.file));
                self.error(at, format_args!("{text:?} is not in {file}"));
            }
        }
    }

    fn block(&mut self, at: &str, block: &mut Block) {
        match block {
            Block::Text(b) => {
                self.text(&format!("{at} title"), &b.title, 50);
                self.optional(&format!("{at} paragraph"), &b.paragraph, 320);
                self.uncited += usize::from(!b.paragraph.trim().is_empty());
                self.count(&format!("{at} points"), b.points.len(), usize::from(b.paragraph.trim().is_empty()), 7);
                for (i, point) in b.points.iter_mut().enumerate() {
                    let at = format!("{at} point {}", i + 1);
                    self.text(&at, &point.text, 130);
                    self.maybe(&at, &mut point.cite);
                }
            }
            Block::Table(b) => {
                self.text(&format!("{at} title"), &b.title, 50);
                self.count(&format!("{at} columns"), b.columns.len(), 2, 4);
                self.count(&format!("{at} rows"), b.rows.len(), 1, 9);
                for column in &b.columns {
                    self.text(&format!("{at} columns"), column, 28);
                }
                for (i, row) in b.rows.iter_mut().enumerate() {
                    let at = format!("{at} row {}", i + 1);
                    self.count(&at, row.cells.len(), b.columns.len(), b.columns.len());
                    for cell in &row.cells {
                        self.text(&at, cell, 95);
                    }
                    self.maybe(&at, &mut row.cite);
                }
            }
            Block::Graph(b) => self.graph(at, b),
            Block::Sequence(b) => {
                self.text(&format!("{at} title"), &b.title, 50);
                self.count(&format!("{at} participants"), b.participants.len(), 2, 5);
                self.count(&format!("{at} steps"), b.steps.len(), 2, 16);
                for (i, name) in b.participants.iter().enumerate() {
                    self.text(&format!("{at} participants"), name, 20);
                    if b.participants[..i].contains(name) {
                        self.error(at, format_args!("participant {:?} is repeated", super::short(name)));
                    }
                }
                for (i, step) in b.steps.iter_mut().enumerate() {
                    let at = format!("{at} step {}", i + 1);
                    match step {
                        Step::Section(s) => self.text(&at, &s.section, 50),
                        Step::Message(m) => {
                            for end in [&m.from, &m.to] {
                                if !b.participants.contains(end) {
                                    self.error(&at, format_args!("{:?} is not a participant", super::short(end)));
                                }
                            }
                            self.text(&at, &m.text, 52);
                            self.maybe(&at, &mut m.cite);
                        }
                    }
                }
            }
            Block::Api(b) => {
                self.text(&format!("{at} title"), &b.title, 50);
                self.count(&format!("{at} protocol"), b.protocol.len(), 0, 8);
                self.count(&format!("{at} operations"), b.operations.len(), 1, 60);
                self.uncited += b.protocol.len();
                for fact in &b.protocol {
                    self.text(&format!("{at} protocol"), &fact.name, 24);
                    self.text(&format!("{at} protocol"), &fact.value, 90);
                }
                for (i, op) in b.operations.iter_mut().enumerate() {
                    let at = format!("{at} operation {}", i + 1);
                    self.text(&format!("{at} group"), &op.group, 26);
                    self.text(&format!("{at} name"), &op.name, 46);
                    self.text(&format!("{at} summary"), &op.summary, 110);
                    self.lines(&format!("{at} parameters"), &op.parameters, 9, 70);
                    self.lines(&format!("{at} response"), &op.response, 9, 70);
                    self.lines(&format!("{at} errors"), &op.errors, 9, 70);
                    self.cite(&at, &mut op.cite);
                }
            }
            Block::Colors(b) => {
                self.text(&format!("{at} title"), &b.title, 50);
                self.count(&format!("{at} colors"), b.colors.len(), 2, 12);
                for (i, color) in b.colors.iter_mut().enumerate() {
                    let at = format!("{at} color {}", i + 1);
                    self.text(&at, &color.name, 24);
                    let hex = color.value.strip_prefix('#');
                    if !hex.is_some_and(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit())) {
                        self.error(&at, "value is #rrggbb");
                    }
                    self.cite(&at, &mut color.cite);
                }
            }
        }
    }

    fn graph(&mut self, at: &str, b: &mut Graph) {
        self.text(&format!("{at} title"), &b.title, 50);
        self.count(&format!("{at} nodes"), b.nodes.len(), 2, 12);
        self.count(&format!("{at} edges"), b.edges.len(), 1, 18);
        let mut ids = BTreeSet::new();
        for (i, node) in b.nodes.iter_mut().enumerate() {
            let at = format!("{at} node {}", i + 1);
            let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
            if !(1..=30).contains(&node.id.len()) || !node.id.bytes().all(plain) {
                self.error(&at, "id is [a-z0-9_]{1,30}");
            }
            if !ids.insert(node.id.clone()) {
                self.error(&at, "id is repeated");
            }
            self.text(&format!("{at} name"), &node.name, 26);
            self.optional(&format!("{at} kind"), &node.kind, 18);
            self.lines(&format!("{at} detail"), &node.detail, 2, 34);
            self.lines(&format!("{at} attributes"), &node.attributes, 6, 34);
            self.lines(&format!("{at} operations"), &node.operations, 6, 34);
            self.cite(&at, &mut node.cite);
        }
        for (i, edge) in b.edges.iter_mut().enumerate() {
            let at = format!("{at} edge {}", i + 1);
            for end in [&edge.from, &edge.to] {
                if !ids.contains(end) {
                    self.error(&at, format_args!("{:?} is not a node", super::short(end)));
                }
            }
            self.optional(&at, &edge.text, 24);
            self.maybe(&at, &mut edge.cite);
        }
    }
}

/// The blocks each chapter is drawn with.
fn shape(chapter: &str, blocks: &[Block]) -> Option<&'static str> {
    let colors = blocks.iter().any(|b| matches!(b, Block::Colors(_)));
    let count = |kind: fn(&Block) -> bool| blocks.iter().filter(|b| kind(b)).count();
    let graphs = count(|b| matches!(b, Block::Graph(_)));
    let sequences = count(|b| matches!(b, Block::Sequence(_)));
    let apis = count(|b| matches!(b, Block::Api(_)));
    match chapter {
        "sequences" => (sequences != blocks.len() || !(1..=3).contains(&sequences))
            .then_some("1 to 3 blocks, all of type sequence"),
        "api" => (apis != 1 || blocks.len() != 1).then_some("one block, of type api"),
        "architecture" | "classes" | "states" | "data" => {
            (graphs != 1 || sequences + apis > 0 || colors || blocks.len() > 2)
                .then_some("one graph and at most one text or table")
        }
        _ => (graphs + sequences + apis > 0 || !(1..=4).contains(&blocks.len()))
            .then_some("1 to 4 blocks of type text, table or colors"),
    }
}

/// Changes each time a chapter is saved or cleared.
pub fn stamp(dir: &Path) -> Option<SystemTime> {
    dir.metadata().and_then(|m| m.modified()).ok()
}

pub fn path(project: &Project) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(base.join("wyss-console/reports").join(hash(project.root.as_os_str().as_bytes())))
}

/// The files a draft quotes, without repeating.
fn quoted<'a>(value: &'a serde_json::Value, files: &mut BTreeSet<&'a str>) {
    match value {
        serde_json::Value::Array(items) => items.iter().for_each(|v| quoted(v, files)),
        serde_json::Value::Object(fields) => {
            files.extend(fields.get("cite").and_then(|c| c.get("file")?.as_str()));
            fields.values().for_each(|v| quoted(v, files));
        }
        _ => {}
    }
}

fn save(dir: &Path, project: &Project, name: &str, input: &mut impl Read) -> io::Result<(usize, usize)> {
    let (data, over) = bounded(input, LIMIT)?;
    if over {
        return Err(invalid("a chapter takes up to 64 KiB"));
    }
    let unreadable = |e: serde_json::Error| io::Error::new(io::ErrorKind::InvalidInput, format!("not a chapter: {}", super::short(&e.to_string())));
    let value: serde_json::Value = serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data)).map_err(unreadable)?; // PowerShell marks UTF-8
    let mut draft: Draft = Draft::deserialize(&value).map_err(unreadable)?;
    let mut files = BTreeSet::new();
    quoted(&value, &mut files);
    // Git would answer with everything under a directory.
    let files: Vec<_> = files.into_iter().filter(|f| open_relative(&project.root, Path::new(f)).is_ok()).collect();
    let listed = if project.has_git && files.is_empty() {
        Some(BTreeSet::new())
    } else if project.has_git {
        let list = git::visible(&project.root, &files, &Scan::new(&|| false))
            .map_err(|_| io::Error::other("git could not list the files of the project"))?;
        Some(list.split(|b| *b == 0).filter(|p| !p.is_empty()).map(<[u8]>::to_vec).collect())
    } else {
        None
    };
    let mut check = Check::new(&project.root, listed, true);
    check.chapter(name, &mut draft.blocks);
    if !check.errors.is_empty() {
        let hidden = check.errors.len().saturating_sub(SHOWN_ERRORS);
        check.errors.truncate(SHOWN_ERRORS);
        if hidden > 0 {
            check.errors.push(format!("and {hidden} more"));
        }
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{name} was not saved\n{}", check.errors.join("\n"))));
    }
    let chapter = Chapter {
        name: name.into(),
        root: project.root.clone(),
        head: project.has_git.then(|| git::head(&project.root)).flatten(),
        written_at: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
        files: check.read.into_iter().filter_map(|(file, found)| Some((file, found?.0))).collect(),
        blocks: draft.blocks,
    };
    let bytes = serde_json::to_vec(&chapter)?;
    if bytes.len() > STORED_LIMIT {
        return Err(invalid("the chapter quotes too many files"));
    }
    let dir = open_cache(dir, PRIVATE, true)?;
    let _guard = lock(&dir)?;
    atomic(&dir, &format!("{name}.json"), &bytes)?;
    Ok((check.cited, check.uncited))
}

/// The chapters that can be drawn, in reading order. Each file is replaced whole, so no lock is needed.
/// A quoted file may have changed since: see `changed`.
pub fn chapters(project: &Project, dir: &Path) -> Vec<Chapter> {
    let Ok(dir) = open_cache(dir, PRIVATE, false) else {
        return Vec::new();
    };
    let read = |name: &&str| {
        let mut file = private_file(&dir, &format!("{name}.json"), OFlag::empty()).ok()?;
        let (data, over) = bounded(&mut file, STORED_LIMIT).ok()?;
        let mut chapter: Chapter = (!over).then(|| serde_json::from_slice(&data).ok()).flatten()?;
        let mut check = Check::new(&project.root, None, false);
        check.chapter(name, &mut chapter.blocks);
        (check.errors.is_empty() && chapter.name == **name && chapter.root == project.root).then_some(chapter)
    };
    CHAPTERS.iter().filter_map(read).collect()
}

/// For each chapter, the files it quotes that are not as they were when it was written.
pub fn changed(project: &Project, chapters: &[Chapter]) -> Vec<Vec<String>> {
    changed_while(project, chapters, || true).unwrap_or_default()
}

/// The same for who cannot wait: nothing if `go_on` says so before all were read.
pub fn changed_while(project: &Project, chapters: &[Chapter], go_on: impl Fn() -> bool) -> Option<Vec<Vec<String>>> {
    // A file that several chapters quote is read once.
    let mut now: BTreeMap<&str, Option<String>> = BTreeMap::new();
    for file in chapters.iter().flat_map(|c| c.files.keys()) {
        if !now.contains_key(file.as_str()) {
            if !go_on() {
                return None;
            }
            now.insert(file, Files::new(&project.root).read(Path::new(file)).map(|(data, _)| hash(&data)));
        }
    }
    Some(chapters.iter().map(|chapter| {
        chapter.files.iter().filter(|(file, digest)| {
            now.get(file.as_str()).and_then(Option::as_ref) != Some(digest)
        }).map(|(file, _)| file.clone()).collect()
    }).collect())
}

/// Moves when a quoted file may have changed, without reading any.
pub fn marks(project: &Project, chapters: &[Chapter]) -> Vec<Option<(SystemTime, u64)>> {
    let files: BTreeSet<_> = chapters.iter().flat_map(|c| c.files.keys()).collect();
    files.into_iter().map(|file| {
        let meta = project.root.join(file).symlink_metadata().ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }).collect()
}

/// What an agent needs to update only what changed.
fn status(project: &Project, dir: &Path, out: &mut impl Write) -> io::Result<()> {
    let kept = chapters(project, dir);
    let changed = changed(project, &kept);
    for name in CHAPTERS {
        let Some((chapter, changed)) = kept.iter().zip(&changed).find(|(c, _)| c.name == *name) else {
            writeln!(out, "{name}: {}", absent(dir, name))?;
            continue;
        };
        let at = chapter.head.as_deref().map(|head| format!(", written at commit {head}")).unwrap_or_default();
        if changed.is_empty() {
            writeln!(out, "{name}: up to date{at}")?;
        } else {
            writeln!(out, "{name}: review{at}, changed files: {}", changed.join(", "))?;
        }
    }
    Ok(())
}

fn absent(dir: &Path, name: &str) -> &'static str {
    if dir.join(format!("{name}.json")).symlink_metadata().is_ok() { "saved but not readable, write it again" } else { "not written" }
}

/// Leaves out what `set` computes or supposes, so that what it took is never too long to go back.
fn compact(value: &mut serde_json::Value) {
    use serde_json::Value;
    match value {
        Value::Array(items) => items.iter_mut().for_each(compact),
        Value::Object(fields) => {
            fields.remove("line");
            fields.values_mut().for_each(compact);
            fields.retain(|_, v| match v {
                Value::Null | Value::Bool(false) => false,
                Value::String(s) => !s.is_empty(),
                Value::Array(items) => !items.is_empty(),
                _ => true,
            });
        }
        _ => {}
    }
}

/// A chapter as `set` takes it.
fn show(project: &Project, dir: &Path, name: &str, out: &mut impl Write) -> io::Result<()> {
    let kept = chapters(project, dir).into_iter().find(|c| c.name == name);
    let chapter = kept.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{name}: {}", absent(dir, name))))?;
    let mut value = serde_json::json!({ "blocks": chapter.blocks });
    compact(&mut value);
    write!(out, "{value}")
}

fn clear(dir: &Path, name: &str) -> io::Result<()> {
    let dir = match open_cache(dir, PRIVATE, false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    let _guard = lock(&dir)?;
    match unlinkat(Some(dir.as_raw_fd()), format!("{name}.json").as_str(), UnlinkatFlags::NoRemoveDir) {
        Ok(()) => nix::port::fs::sync_dir(&dir),
        Err(nix::errno::Errno::ENOENT) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn command(project: &Project, args: &[&str], input: &mut impl Read, out: &mut impl Write) -> io::Result<()> {
    let (action, name) = match args {
        ["guide"] => return out.write_all(GUIDE.as_bytes()),
        ["status"] => ("status", ""),
        [action @ ("set" | "clear" | "show"), name] if CHAPTERS.contains(name) => (*action, *name),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("usage: wyss-panel report guide | report status | report show <chapter> | report set <chapter> < chapter.json | report clear <chapter> (chapter: {})", CHAPTERS.join(", ")),
            ));
        }
    };
    let dir = path(project).ok_or_else(|| invalid("no XDG state directory"))?;
    match action {
        "clear" => return clear(&dir, name),
        "status" => return status(project, &dir, out),
        "show" => return show(project, &dir, name, out),
        _ => {}
    }
    let (cited, uncited) = save(&dir, project, name, input)?;
    writeln!(out, "{name} saved: {cited} quotations checked, {uncited} statements without one")
}

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
