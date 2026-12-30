//! Who uses whom, read from the text of the files: imports, calls to a route and tables. It is a
//! reading of names, not a compiler: what it cannot follow is left out.
use super::classify::{APPLICATION, DATA, DOMAIN, ENTRY, SCREEN, extension};
use super::{File, GroupKind, REST};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// One step of a request. A call to a route says which services that route uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flow {
    pub from: usize,
    pub to: usize,
    pub http: bool,
    pub via: Vec<usize>,
}

pub(super) struct Links {
    pub pairs: Vec<(usize, usize)>,
    pub flows: Vec<Flow>,
    pub tables: Vec<Vec<String>>,
}

type Paths<'a> = HashMap<&'a str, usize>;

fn name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn ident(text: &str) -> &str {
    &text[..text.find(|c| !name_char(c)).unwrap_or(text.len())]
}

fn idents(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !name_char(c)).filter(|w| !w.is_empty())
}

/// What follows each whole `word` of `text`, and where it starts.
fn after<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = (usize, &'a str)> {
    let whole = |at: usize| {
        let open = word.starts_with(name_char) && text[..at].ends_with(name_char);
        let close = word.ends_with(name_char) && text[at + word.len()..].starts_with(name_char);
        !open && !close
    };
    text.match_indices(word).filter(move |(at, _)| whole(*at)).map(move |(at, _)| (at, &text[at + word.len()..]))
}

/// The text between quotes at the start of `text`.
fn quoted(text: &str) -> Option<&str> {
    let quote = text.chars().next().filter(|c| matches!(c, '\'' | '"' | '`'))?;
    let rest = &text[1..];
    let end = rest.find([quote, '\n'])?;
    rest[end..].starts_with(quote).then_some(&rest[..end])
}

/// `a/b/../c` as `a/c`.
fn normal(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(out.pop()),
            part => out.push(part),
        }
    }
    out.join("/")
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn join(folder: &str, rest: &str) -> String {
    if folder.is_empty() { rest.into() } else { format!("{folder}/{rest}") }
}

fn script(path: &str) -> bool {
    matches!(extension(path), "ts" | "tsx" | "js" | "jsx" | "mjs" | "vue" | "svelte")
}

struct Import<'a> {
    names: &'a str,
    from: &'a str,
}

fn script_imports(text: &str) -> Vec<Import<'_>> {
    let mut out = Vec::new();
    for word in ["from", "import", "require"] {
        for (at, rest) in after(text, word) {
            let rest = rest.trim_start();
            let rest = rest.strip_prefix('(').map_or(rest, str::trim_start);
            let Some(from) = quoted(rest) else { continue };
            // The names go from the `import` of this same line to here.
            let start = if word == "from" { text[..at].rfind("import").or(text[..at].rfind("export")) } else { None };
            out.push(Import { names: start.map_or("", |s| text[s + 6..at].trim()), from });
        }
    }
    out
}

/// The packages of the same repository, by name.
fn packages<'a>(files: &'a [File], paths: &Paths) -> HashMap<&'a str, usize> {
    files.iter().filter(|f| f.path.ends_with("package.json")).filter_map(|f| {
        let (_, rest) = after(f.text.as_deref()?, "\"name\"").next()?;
        let name = quoted(rest.trim_start().strip_prefix(':')?.trim_start())?;
        let entry = ["src/index.ts", "src/index.tsx", "index.ts", "src/index.js", "index.js"].iter()
            .find_map(|e| paths.get(join(folder(&f.path), e).as_str()))?;
        Some((name, *entry))
    }).collect()
}

fn script_target(path: &str, from: &str, paths: &Paths, packages: &HashMap<&str, usize>) -> Option<usize> {
    let whole = if from.starts_with('.') {
        normal(&join(folder(path), from))
    } else if let Some(rest) = from.strip_prefix("@/").or(from.strip_prefix("~/")) {
        let at = path.find("src/").filter(|at| *at == 0 || path[..*at].ends_with('/'))?;
        normal(&format!("{}src/{rest}", &path[..at]))
    } else {
        return packages.get(from).copied();
    };
    let base = whole.strip_suffix(".js").or(whole.strip_suffix(".jsx")).unwrap_or(&whole);
    paths.get(whole.as_str()).copied().or_else(|| {
        [".ts", ".tsx", ".js", ".jsx", ".vue", ".svelte", "/index.ts", "/index.tsx", "/index.js"].iter().find_map(|end| paths.get(format!("{base}{end}").as_str()).copied())
    })
}

/// The folder where the crate of a file starts, for each folder with a `lib.rs` or a `main.rs`.
fn rust_root<'a>(path: &'a str, paths: &Paths) -> Option<&'a str> {
    let mut at = folder(path);
    loop {
        if ["lib.rs", "main.rs"].iter().any(|n| paths.contains_key(join(at, n).as_str())) {
            return Some(at);
        }
        if at.is_empty() {
            return None;
        }
        at = folder(at);
    }
}

fn rust_target(root: &str, parts: &[&str], paths: &Paths) -> Option<usize> {
    (1..=parts.len()).rev().find_map(|n| {
        let base = join(root, &parts[..n].join("/"));
        paths.get(format!("{base}.rs").as_str()).or(paths.get(format!("{base}/mod.rs").as_str())).copied()
    })
}

/// The paths of `a::b::{c, d::e}`, as lists of names.
fn rust_paths(text: &str) -> Vec<Vec<&str>> {
    let mut parts = Vec::new();
    let mut rest = text;
    loop {
        if let Some(inner) = rest.strip_prefix('{') {
            let (mut depth, mut start, mut out) = (0, 0, Vec::new());
            for (i, c) in inner.char_indices().take(4000) {
                match c {
                    '{' => depth += 1,
                    '}' if depth > 0 => depth -= 1,
                    ',' | '}' if depth == 0 => {
                        for tail in rust_paths(inner[start..i].trim()) {
                            out.push(parts.iter().copied().chain(tail).collect());
                        }
                        start = i + 1;
                        if c == '}' { break }
                    }
                    _ => {}
                }
            }
            return out;
        }
        let name = ident(rest);
        if name.is_empty() {
            return vec![parts];
        }
        parts.push(name);
        match rest[name.len()..].strip_prefix("::") {
            Some(more) => rest = more,
            None => return vec![parts],
        }
    }
}

fn rust_links(files: &[File], paths: &Paths, add: &mut impl FnMut(usize, usize)) {
    // The library of a crate is called by the name of its package.
    let crates: Vec<(String, String)> = files.iter().filter(|f| f.path.ends_with("Cargo.toml")).filter_map(|f| {
        let text = f.text.as_deref()?;
        let (_, rest) = after(&text[text.find("[package]")?..], "name").next()?;
        let name = quoted(rest.trim_start().strip_prefix('=')?.trim_start())?;
        let root = join(folder(&f.path), "src");
        paths.contains_key(join(&root, "lib.rs").as_str()).then(|| (name.replace('-', "_"), root))
    }).collect();
    for (i, file) in files.iter().enumerate().filter(|(_, f)| f.path.ends_with(".rs")) {
        let (Some(text), Some(root)) = (file.text.as_deref(), rust_root(&file.path, paths)) else { continue };
        // The `super` of the tests written in a file is the file.
        let text = &text[..text.find("\nmod tests").unwrap_or(text.len())];
        let mut go = |root: &str, base: &[&str], rest: &str| {
            for path in rust_paths(rest) {
                let whole: Vec<&str> = base.iter().copied().chain(path).collect();
                if let Some(to) = rust_target(root, &whole, paths) { add(i, to) }
            }
        };
        for (_, rest) in after(text, "crate").filter_map(|(at, r)| Some((at, r.strip_prefix("::")?))) {
            go(root, &[], rest);
        }
        for (name, root) in &crates {
            for (_, rest) in after(text, name).filter_map(|(at, r)| Some((at, r.strip_prefix("::")?))) {
                go(root, &[], rest);
            }
        }
        let own = file.path[root.len()..].trim_start_matches('/').trim_end_matches(".rs").trim_end_matches("/mod");
        let own: Vec<&str> = own.split('/').collect();
        for (at, rest) in after(text, "super").filter_map(|(at, r)| Some((at, r.strip_prefix("::")?))) {
            // `super::super::` is counted by its last one; inside a `mod tests` it is this file.
            if rest.starts_with("super::") { continue }
            let up = 1 + text.as_bytes()[..at].rchunks(7).take_while(|c| *c == b"super::").count();
            if up <= own.len() { go(root, &own[..own.len() - up], rest) }
        }
    }
}

fn python_links(files: &[File], paths: &Paths, add: &mut impl FnMut(usize, usize)) {
    let module = |base: &str| paths.get(format!("{base}.py").as_str()).or(paths.get(format!("{base}/__init__.py").as_str())).copied();
    for (i, file) in files.iter().enumerate().filter(|(_, f)| f.path.ends_with(".py")) {
        let Some(text) = file.text.as_deref() else { continue };
        let here = folder(&file.path);
        let mut seen = |dotted: &str, names: &str| {
            let up = dotted.len() - dotted.trim_start_matches('.').len();
            let inner = dotted[up..].replace('.', "/");
            let mut roots = vec![here];
            while let Some(last) = roots.last().filter(|r| !r.is_empty()) { roots.push(folder(last)) }
            let roots = if up > 0 { roots.get(up - 1..up).unwrap_or_default().to_vec() } else { roots };
            for root in roots {
                for root in [root.to_owned(), join(root, "src")] {
                    let base = if inner.is_empty() { root.clone() } else { join(&root, &inner) };
                    // `from a import b`: `b` may be a file.
                    let named: Vec<usize> = idents(names).filter_map(|n| module(&join(&base, n))).collect();
                    let whole = module(&base).filter(|_| named.is_empty());
                    if !named.is_empty() || whole.is_some() {
                        named.into_iter().chain(whole).for_each(|to| add(i, to));
                        return;
                    }
                }
            }
        };
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            let line = line.trim_start();
            if let Some((from, names)) = line.strip_prefix("from ").and_then(|l| l.split_once(" import ")) {
                let mut names = names.to_owned();
                if names.contains('(') && !names.contains(')') {
                    for more in lines.by_ref() {
                        names.push(' ');
                        names.push_str(more);
                        if more.contains(')') { break }
                    }
                }
                seen(from.trim(), &names);
            } else if let Some(names) = line.strip_prefix("import ") {
                for name in names.split(',') {
                    seen(name.split_whitespace().next().unwrap_or_default(), "");
                }
            }
        }
    }
}

/// A route without what changes from one call to another: `v1/pedidos/*`.
fn route(text: &str) -> String {
    let text = text.split('?').next().unwrap_or_default();
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let skip = if rest.starts_with("${") || c == '{' { rest.find('}').map(|end| end + 1) } else if c == ':' { Some(1 + ident(&rest[1..]).len()) } else { None };
        match skip {
            Some(n) => { out.push('*'); rest = &rest[n..] }
            None => { out.push(c); rest = &rest[c.len_utf8()..] }
        }
    }
    // Where the service hangs from is not written by both sides.
    let parts: Vec<&str> = out.split('/').filter(|p| !p.is_empty()).collect();
    let skip = parts.iter().take_while(|p| **p == "api" || (p.len() == 2 && p.starts_with('v') && p.as_bytes()[1].is_ascii_digit())).count();
    parts[skip..].join("/")
}

const VERBS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

struct Route {
    verb: &'static str,
    path: String,
    file: usize,
    via: BTreeSet<usize>,
}

/// `readonly orders: Orders` in a constructor: what `this.orders` is.
fn members(text: &str) -> HashMap<&str, &str> {
    after(text, "readonly").filter_map(|(_, rest)| {
        let rest = rest.trim_start();
        let name = ident(rest);
        let kind = ident(rest[name.len()..].strip_prefix(':')?.trim_start());
        (!name.is_empty() && !kind.is_empty()).then_some((name, kind))
    }).collect()
}

struct Reading<'a> {
    files: &'a [File],
    /// What each file imports.
    uses: Vec<BTreeSet<usize>>,
    /// The classes of each file, and the files that implement each interface.
    classes: HashSet<(usize, &'a str)>,
    implements: BTreeMap<&'a str, BTreeSet<usize>>,
}

impl<'a> Reading<'a> {
    fn new(files: &'a [File], uses: Vec<BTreeSet<usize>>) -> Self {
        let (mut classes, mut implements) = (HashSet::new(), BTreeMap::<&str, BTreeSet<usize>>::new());
        for (i, file) in files.iter().enumerate().filter(|(_, f)| script(&f.path) && matches!(f.layer, Some(ENTRY..=DATA))) {
            for (_, rest) in after(file.text.as_deref().unwrap_or_default(), "class") {
                let rest = rest.trim_start();
                classes.insert((i, ident(rest)));
                let head = &rest[..rest.find('{').unwrap_or(0)];
                if let Some((_, names)) = after(head, "implements").next() {
                    for n in idents(names) { implements.entry(n).or_default().insert(i); }
                }
            }
        }
        Self { files, uses, classes, implements }
    }

    /// The files that are the `kind` that `file` asks for.
    fn behind(&self, file: usize, kind: &str) -> BTreeSet<usize> {
        let own: BTreeSet<usize> = self.uses[file].iter().copied()
            .filter(|to| self.classes.contains(&(*to, kind)) && matches!(self.files[*to].layer, Some(APPLICATION | DATA))).collect();
        if own.is_empty() { self.implements.get(kind).into_iter().flatten().copied().filter(|to| *to != file).collect() } else { own }
    }

    fn routes(&self) -> Vec<Route> {
        let mut out = Vec::new();
        for (i, file) in self.files.iter().enumerate().filter(|(_, f)| f.layer != Some(SCREEN) && f.layer != Some(REST)) {
            let Some(text) = file.text.as_deref() else { continue };
            if let Some((_, rest)) = after(text, "@Controller").next() {
                let base = rest.trim_start().strip_prefix('(').and_then(|r| quoted(r.trim_start())).unwrap_or_default();
                let members = members(text);
                let mut found: Vec<(usize, &'static str, &str)> = VERBS.iter().zip(["@Get", "@Post", "@Put", "@Patch", "@Delete"])
                    .flat_map(|(verb, word)| after(text, word).map(move |(at, rest)| (at, *verb, rest))).collect();
                found.sort_by_key(|f| f.0);
                for (n, (at, verb, rest)) in found.iter().enumerate() {
                    let path = rest.trim_start().strip_prefix('(').and_then(|r| quoted(r.trim_start())).unwrap_or_default();
                    let body = &text[*at..found.get(n + 1).map_or(text.len(), |next| next.0)];
                    let via = after(body, "this").filter_map(|(_, r)| members.get(ident(r.strip_prefix('.')?))).flat_map(|kind| self.behind(i, kind)).collect();
                    out.push(Route { verb, path: route(&format!("{base}/{path}")), file: i, via });
                }
            } else {
                // `router.get("/x"`, with the prefix the router was made with.
                let base = after(text, "prefix").find_map(|(_, r)| quoted(r.trim_start().strip_prefix('=')?.trim_start())).unwrap_or_default();
                for verb in VERBS {
                    for (at, rest) in after(text, verb) {
                        let Some(path) = rest.strip_prefix('(').and_then(|r| quoted(r.trim_start())) else { continue };
                        if text[..at].ends_with('.') && (path.starts_with('/') || path.is_empty() && !base.is_empty()) {
                            out.push(Route { verb, path: route(&format!("{base}/{path}")), file: i, via: BTreeSet::new() });
                        }
                    }
                }
            }
        }
        out.retain(|r| !r.path.is_empty());
        out
    }
}

type Calls = BTreeMap<usize, BTreeSet<usize>>;

/// The routes that `text` calls: their file, and the services behind them.
fn calls(text: &str, routes: &HashMap<&str, Vec<&Route>>) -> Calls {
    let mut out = Calls::new();
    if routes.is_empty() {
        return out;
    }
    for (at, _) in text.match_indices(['\'', '"', '`']) {
        let Some(path) = quoted(&text[at..]).filter(|p| p.len() > 1 && p.starts_with('/') || p.starts_with("${")) else { continue };
        // `${base}/orders`
        let path = if path.starts_with("${") { path.find('}').map_or("", |end| &path[end + 1..]) } else { path };
        let before = text[..at].trim_end().trim_end_matches('(').to_ascii_lowercase();
        let verb = VERBS.iter().find(|v| before.ends_with(&format!(".{v}")));
        for found in routes.get(route(path).as_str()).into_iter().flatten().filter(|r| verb.is_none_or(|v| *v == r.verb)) {
            out.entry(found.file).or_default().extend(&found.via);
        }
    }
    out
}

/// The tables a project creates, with the file that does it.
fn tables(files: &[File]) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for (i, file) in files.iter().enumerate().filter(|(_, f)| f.layer != Some(REST)) {
        let Some(text) = file.lower.as_deref() else { continue };
        if file.path.ends_with(".sql") {
            for (_, rest) in after(text, "create table") {
                let rest = rest.trim_start();
                let rest = rest.strip_prefix("if not exists").map_or(rest, str::trim_start).replace('"', "");
                let name = &rest[..rest.find(|c: char| !name_char(c) && c != '.').unwrap_or(rest.len())];
                if !name.is_empty() { out.entry(name.to_owned()).or_insert(i); }
            }
        } else if file.layer == Some(DATA) {
            for word in ["create_table", "createtable"] {
                for name in after(text, word).filter_map(|(_, r)| quoted(r.strip_prefix('(')?.trim_start())) {
                    out.entry(name.to_owned()).or_insert(i);
                }
            }
        }
    }
    out
}

fn uses_table(text: &str, name: &str) -> bool {
    if name.contains('.') {
        return after(text, name).next().is_some();
    }
    after(text, name).any(|(at, _)| {
        let before = text[..at].trim_end_matches([' ', '\n', '\t', '"', '\'', '`', '(']);
        ["from", "join", "into", "update", "table", "__tablename__ ="].iter().any(|w| before.ends_with(w))
    })
}

pub(super) fn read(files: &[File]) -> Links {
    let paths: Paths = files.iter().enumerate().map(|(i, f)| (f.path.as_str(), i)).collect();
    let text = |i: usize| files[i].text.as_deref().unwrap_or_default();
    let mut uses = vec![BTreeSet::new(); files.len()];
    let mut add = |a: usize, b: usize| if a != b { uses[a].insert(b); };
    let packages = packages(files, &paths);
    let mut named: Vec<Vec<(usize, &str)>> = vec![Vec::new(); files.len()];
    for (i, file) in files.iter().enumerate().filter(|(_, f)| script(&f.path)) {
        for import in script_imports(text(i)) {
            if let Some(to) = script_target(&file.path, import.from, &paths, &packages) {
                add(i, to);
                named[i].push((to, import.names));
            }
        }
    }
    rust_links(files, &paths, &mut add);
    python_links(files, &paths, &mut add);
    let read = Reading::new(files, uses);
    let routes = read.routes();
    let mut by_path: HashMap<&str, Vec<&Route>> = HashMap::new();
    for r in &routes { by_path.entry(&r.path).or_default().push(r) }

    let mut flows: BTreeMap<(usize, usize), (bool, BTreeSet<usize>)> = BTreeMap::new();
    let mut flow = |a: usize, b: usize, http: bool, via: &BTreeSet<usize>| {
        if a != b {
            let step = flows.entry((a, b)).or_insert((http, BTreeSet::new()));
            step.1.extend(via);
        }
    };
    let none = BTreeSet::new();
    let screen = |f: &File| f.layer == Some(SCREEN) && !f.path.ends_with(".d.ts");
    let feature = |f: &File| f.kind == GroupKind::Feature;
    // A file of functions calls different routes in each one: who imports one calls only its routes.
    let pieces: HashMap<usize, HashMap<&str, Calls>> = files.iter().enumerate().filter(|(_, f)| screen(f) && matches!(extension(&f.path), "ts" | "js")).map(|(i, _)| {
        let whole = text(i);
        let cuts: Vec<usize> = std::iter::once(0).chain(whole.match_indices("\nexport ").map(|(at, _)| at + 1)).chain([whole.len()]).collect();
        (i, cuts.windows(2).filter_map(|cut| {
            let piece = &whole[cut[0]..cut[1]];
            let mut rest = piece.strip_prefix("export ")?;
            loop {
                let word = ident(rest);
                rest = rest[word.len()..].trim_start();
                match word {
                    "default" | "async" => {}
                    "function" | "const" | "class" => return Some((ident(rest), calls(piece, &by_path))),
                    _ => return None,
                }
            }
        }).collect())
    }).collect();
    let mut pairs: BTreeSet<(usize, usize)> = read.uses.iter().enumerate().flat_map(|(a, to)| to.iter().map(move |b| (a, *b))).collect();
    for (i, file) in files.iter().enumerate() {
        if screen(file) {
            let direct = calls(text(i), &by_path);
            pairs.extend(direct.keys().map(|to| (i, *to)));
            if !feature(file) { continue }
            for (to, via) in &direct { flow(i, *to, true, via) }
            for (to, names) in &named[i] {
                let Some(piece) = pieces.get(to).filter(|_| feature(&files[*to])) else { continue };
                for called in idents(names).filter_map(|n| piece.get(n)).flatten() {
                    flow(i, *to, false, &none);
                    flow(i, *called.0, true, called.1);
                }
            }
        } else if file.layer == Some(ENTRY) && !file.assembly {
            let mut known = false;
            for r in routes.iter().filter(|r| r.file == i) {
                for to in &r.via { known = true; flow(i, *to, false, &none) }
            }
            if !known {
                for to in read.uses[i].iter().filter(|to| matches!(files[**to].layer, Some(APPLICATION..=DATA)) && files[**to].group == file.group) { flow(i, *to, false, &none) }
            }
        } else if file.layer == Some(APPLICATION) && !file.assembly {
            for to in read.uses[i].iter().filter(|to| matches!(files[**to].layer, Some(DOMAIN | DATA)) && files[**to].group == file.group) { flow(i, *to, false, &none) }
            // What it asks for by its interface is done by whoever implements it.
            for (name, by) in read.implements.iter().filter(|(_, by)| !by.contains(&i)) {
                let declared = after(text(i), "interface").any(|(_, r)| ident(r.trim_start()) == *name);
                if declared || script_imports(text(i)).iter().any(|m| idents(m.names).any(|n| n == *name)) {
                    for to in by.iter().filter(|to| matches!(files[**to].layer, Some(APPLICATION | DATA))) { flow(i, *to, false, &none) }
                }
            }
        }
    }
    let created = tables(files);
    let mut held = vec![Vec::new(); files.len()];
    for (i, file) in files.iter().enumerate().filter(|(_, f)| f.layer == Some(DATA) && !f.path.ends_with(".sql")) {
        for (name, by) in created.iter().filter(|(name, by)| **by != i && uses_table(file.lower.as_deref().unwrap_or_default(), name)) {
            pairs.insert((i, *by));
            flow(i, *by, false, &none);
            held[i].push(name.clone());
        }
    }
    let flows = flows.into_iter().map(|((from, to), (http, via))| Flow { from, to, http, via: via.into_iter().collect() }).collect();
    Links { pairs: pairs.into_iter().collect(), flows, tables: held }
}
