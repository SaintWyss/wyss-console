use super::*;
use serde_json::{Value, json};
use std::fs;
use std::process::Command;

struct Case {
    _fixture: crate::project::tests::Fixture,
    project: Project,
    dir: PathBuf,
}

/// A git project with a committed file, a new one, an ignored one and local settings.
fn case() -> Case {
    let fixture = crate::project::tests::Fixture::new();
    let root = fixture.0.join("project");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {\n    serve(8080);\n}\n").unwrap();
    fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
    fs::write(root.join("ignored.txt"), "ignored content\n").unwrap();
    fs::write(root.join(".env"), "KEY=synthetic\n").unwrap();
    fs::write(root.join(".env.example"), "KEY=change me\n").unwrap();
    fs::write(fixture.0.join("outside.txt"), "outside content\n").unwrap();
    for args in [&["init", "-q"][..], &["add", "src", ".gitignore", ".env"]] {
        assert!(Command::new("git").args(args).current_dir(&root).status().unwrap().success());
    }
    fs::write(root.join("new.rs"), "fn added() {}\n").unwrap();
    let project = Project { root, has_git: true };
    Case { dir: fixture.0.join("wyss-console/reports/id"), _fixture: fixture, project }
}

fn cite() -> Value {
    json!({"file": "src/main.rs", "text": "serve(8080)"})
}

fn node(id: &str) -> Value {
    json!({"id": id, "name": id, "cite": cite()})
}

fn graph() -> Value {
    json!({"blocks": [{"type": "graph", "title": "Parts", "nodes": [node("a"), node("b")],
        "edges": [{"from": "a", "to": "b", "kind": "calls", "text": "starts"}]}]})
}

fn text(point: Value) -> Value {
    json!({"blocks": [{"type": "text", "title": "Scope", "points": [point]}]})
}

impl Case {
    fn set(&self, chapter: &str, value: &Value) -> io::Result<(usize, usize)> {
        save(&self.dir, &self.project, chapter, &mut value.to_string().as_bytes())
    }

    fn refused(&self, chapter: &str, value: &Value, reason: &str) {
        let error = self.set(chapter, value).expect_err(reason).to_string();
        assert!(error.contains(reason), "{reason:?} is not in {error:?}");
        assert!(chapters(&self.project, &self.dir).iter().all(|c| c.name != chapter), "kept: {reason}");
    }
}

#[test]
fn report_keeps_checked_chapters_in_reading_order() {
    let case = case();
    let risks = json!({"blocks": [{"type": "table", "title": "Open", "columns": ["Problem", "Fix"],
        "rows": [{"cells": ["Fixed port", "Read it from the settings"], "cite": cite()}, {"cells": ["No tests", "Add them"]}]}]});
    assert_eq!(case.set("risks", &risks).unwrap(), (1, 1));
    assert_eq!(case.set("architecture", &graph()).unwrap(), (2, 1));
    let sequence = json!({"blocks": [{"type": "sequence", "title": "Start", "participants": ["User", "Main"], "steps": [
        {"section": "alt first run"}, {"from": "User", "to": "Main", "text": "run", "cite": cite()},
        {"from": "Main", "to": "User", "text": "ready", "reply": true}]}]});
    assert_eq!(case.set("sequences", &sequence).unwrap(), (1, 1));
    let api = json!({"blocks": [{"type": "api", "title": "HTTP", "protocol": [{"name": "Port", "value": "8080"}],
        "operations": [{"group": "Health", "name": "GET /", "summary": "Answers", "response": ["ok: bool"], "cite": cite()}]}]});
    assert_eq!(case.set("api", &api).unwrap(), (1, 1));
    let design = json!({"blocks": [{"type": "colors", "title": "Colors", "colors": [
        {"name": "ink", "value": "#101010", "cite": cite()}, {"name": "paper", "value": "#FAFAFA", "cite": cite()}]}]});
    assert_eq!(case.set("design", &design).unwrap(), (2, 0));

    let kept = chapters(&case.project, &case.dir);
    let names: Vec<_> = kept.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["architecture", "sequences", "api", "design", "risks"]);
    let Block::Graph(drawn) = &kept[0].blocks[0] else { panic!("not a graph") };
    assert_eq!((drawn.nodes[0].cite.line, drawn.edges[0].kind), (2, EdgeKind::Calls));
    assert_eq!(kept[0].files["src/main.rs"], hash(&fs::read(case.project.root.join("src/main.rs")).unwrap()));

    let other = Project { root: case.project.root.join("src"), has_git: true };
    assert!(chapters(&other, &case.dir).is_empty(), "showed the report of another project");
    clear(&case.dir, "risks").unwrap();
    clear(&case.dir, "risks").unwrap();
    assert_eq!(chapters(&case.project, &case.dir).len(), 4);
}

#[test]
fn report_quotes_only_visible_files_of_the_project() {
    let case = case();
    assert_eq!(case.set("security", &quoting("new.rs", "fn added")).unwrap(), (1, 0));
    assert_eq!(case.set("security", &quoting(".env.example", "KEY=change me")).unwrap(), (1, 0));
    // The agent does not choose the line.
    let numbered = text(json!({"text": "A fact", "cite": {"file": "src/main.rs", "text": "serve", "line": 99}}));
    case.set("security", &numbered).unwrap();
    let kept = chapters(&case.project, &case.dir);
    let Block::Text(block) = &kept[0].blocks[0] else { panic!("not a text") };
    assert_eq!(block.points[0].cite.as_ref().unwrap().line, 2);

    let absolute = case.project.root.join("src/main.rs");
    for (file, words) in [
        ("missing.rs", "anything"),
        ("ignored.txt", "ignored content"),
        (".env", "KEY=synthetic"),
        ("../outside.txt", "outside content"),
        ("src/../../outside.txt", "outside content"),
        (".git/config", "[core]"),
        ("src", "main"),
        (absolute.to_str().unwrap(), "serve(8080)"),
    ] {
        case.refused("overview", &quoting(file, words), "cannot quote");
    }
    case.refused("overview", &quoting("src/main.rs", "serve(9090)"), "is not in src/main.rs");
    case.refused("overview", &quoting("src/main.rs", "fn main() {\n    serve"), "quote one line");
    case.refused("overview", &quoting("src/main.rs", "  }"), "quote one line");

    // Without git there is no list, and the other limits still hold.
    let plain = Project { root: case.project.root.clone(), has_git: false };
    for (file, words) in [(".env", "KEY=synthetic"), (".git/config", "[core]"), ("../outside.txt", "outside content")] {
        let value = quoting(file, words).to_string();
        let error = save(&case.dir, &plain, "overview", &mut value.as_bytes()).unwrap_err();
        assert!(error.to_string().contains("cannot quote"), "{error}");
    }
}

#[cfg(unix)]
#[test]
fn report_does_not_follow_links_and_stays_private() {
    use std::os::unix::fs::{MetadataExt, symlink};
    let case = case();
    symlink("../outside.txt", case.project.root.join("link.txt")).unwrap();
    let linked = text(json!({"text": "A fact", "cite": {"file": "link.txt", "text": "outside content"}}));
    case.refused("overview", &linked, "cannot quote");
    case.set("architecture", &graph()).unwrap();
    let mode = |p: &Path| fs::metadata(p).unwrap().mode() & 0o777;
    assert_eq!((mode(&case.dir), mode(&case.dir.join("architecture.json"))), (0o700, 0o600));
}

#[test]
fn report_refuses_what_could_not_be_drawn() {
    let case = case();
    let with = |pointer: &str, value: Value| {
        let mut chapter = graph();
        *chapter.pointer_mut(pointer).unwrap() = value;
        chapter
    };
    let many: Vec<_> = (0..13).map(|i| node(&format!("n{i}"))).collect();
    for (value, reason) in [
        (with("/blocks/0/edges/0/to", json!("zz")), "is not a node"),
        (with("/blocks/0/nodes/1/id", json!("a")), "id is repeated"),
        (with("/blocks/0/nodes/1/id", json!("B!")), "id is [a-z0-9_]"),
        (with("/blocks/0/nodes/1/name", json!("x".repeat(27))), "27 characters, at most 26"),
        (with("/blocks/0/nodes/1/name", json!("two\nlines")), "one line of plain text"),
        (with("/blocks/0/nodes/1/name", json!(" ")), "text is missing"),
        (with("/blocks/0/nodes", json!(many)), "2 to 12 items, found 13"),
        (with("/blocks/0/edges/0/kind", json!("likes")), "not a chapter"),
        (with("/blocks/0/nodes/1", json!({"id": "b", "name": "b"})), "missing field `cite`"),
        (with("/blocks/0/nodes/1", json!({"id": "b", "name": "b", "x": 10, "cite": cite()})), "unknown field `x`"),
        (with("/blocks/0/type", json!("html")), "not a chapter"),
        (with("/blocks", json!([])), "one graph"),
        (json!({"blocks": [], "script": ""}), "unknown field `script`"),
    ] {
        case.refused("architecture", &value, reason);
    }
    case.refused("overview", &graph(), "1 to 4 blocks");
    case.refused("api", &graph(), "of type api");
    case.refused("sequences", &graph(), "of type sequence");
    let step = |to: &str| json!({"from": "A", "to": to, "text": "asks"});
    let sequence = |names: Value, to: &str| json!({"blocks": [{"type": "sequence", "title": "S", "participants": names, "steps": [step(to), step(to)]}]});
    case.refused("sequences", &sequence(json!(["A", "B"]), "C"), "is not a participant");
    case.refused("sequences", &sequence(json!(["A", "A"]), "A"), "is repeated");
    let table = json!({"blocks": [{"type": "table", "title": "T", "columns": ["A", "B"], "rows": [{"cells": ["1"]}]}]});
    case.refused("risks", &table, "2 to 2 items, found 1");
    let color = |value: &str| json!({"name": "ink", "value": value, "cite": cite()});
    let colors = json!({"blocks": [{"type": "colors", "title": "C", "colors": [color("#101010"), color("red")]}]});
    case.refused("design", &colors, "value is #rrggbb");
    case.refused("overview", &text(json!({"text": "x".repeat(LIMIT)})), "up to 64 KiB");
    let long: Vec<_> = (0..7).map(|_| json!({"text": "x".repeat(131)})).collect();
    let block = json!({"type": "text", "title": "T", "points": long});
    case.refused("overview", &json!({"blocks": [block, block, block, block]}), "and 3 more");
}

fn quoting(file: &str, words: &str) -> Value {
    text(json!({"text": "A fact", "cite": {"file": file, "text": words}}))
}

#[test]
fn report_quotes_the_bytes_of_the_file() {
    let case = case();
    fs::write(case.project.root.join("latin.txt"), b"abc\xff def\n\tcaf\xe9 con leche\n").unwrap();
    case.refused("overview", &quoting("latin.txt", "abc\u{fffd}"), "is not in latin.txt");
    assert_eq!(case.set("overview", &quoting("latin.txt", " con leche")).unwrap(), (1, 0));
}

#[test]
fn report_quotes_no_control_characters() {
    let case = case();
    fs::write(case.project.root.join("nul.txt"), b"ab\0cd\n").unwrap();
    case.refused("overview", &quoting("nul.txt", "ab\0cd"), "without control characters");
}

#[test]
fn report_counts_a_paragraph_as_a_statement_without_a_quotation() {
    let case = case();
    let paragraph = json!({"blocks": [{"type": "text", "title": "Scope", "paragraph": "Serves pages."}]});
    assert_eq!(case.set("overview", &paragraph).unwrap(), (0, 1));
}

#[test]
fn report_draws_no_colors_beside_a_graph() {
    let case = case();
    let mut colored = graph();
    let colors = json!({"type": "colors", "title": "C", "colors": [
        {"name": "ink", "value": "#101010", "cite": cite()}, {"name": "ink", "value": "#101010", "cite": cite()}]});
    colored["blocks"].as_array_mut().unwrap().push(colors);
    case.refused("architecture", &colored, "one graph");
}

#[test]
fn report_works_in_a_large_repository() {
    let case = case();
    let root = &case.project.root;
    // More names than the output of one git command may hold.
    let many = root.join("d".repeat(200));
    fs::create_dir(&many).unwrap();
    for i in 0..1400 {
        fs::write(many.join(format!("{i:04}")), "").unwrap();
    }
    assert_eq!(case.set("overview", &quoting("src/main.rs", "serve(8080)")).unwrap(), (1, 0));
    // A name is never a pattern.
    fs::write(root.join("[a].rs"), "fn odd() {}\n").unwrap();
    assert_eq!(case.set("overview", &quoting("[a].rs", "fn odd")).unwrap(), (1, 0));
}

#[test]
fn report_keeps_the_last_good_chapter_and_checks_the_command() {
    let case = case();
    case.set("architecture", &graph()).unwrap();
    case.set("architecture", &json!({"blocks": []})).unwrap_err();
    assert_eq!(chapters(&case.project, &case.dir).len(), 1);
    // What was kept is checked again before drawing it, but its files may have moved on.
    fs::write(case.project.root.join("src/main.rs"), "// empty\n").unwrap();
    assert_eq!(chapters(&case.project, &case.dir).len(), 1);
    let mut kept: Value = serde_json::from_slice(&fs::read(case.dir.join("architecture.json")).unwrap()).unwrap();
    kept["blocks"][0]["edges"][0]["to"] = json!("zz");
    fs::write(case.dir.join("architecture.json"), kept.to_string()).unwrap();
    assert!(chapters(&case.project, &case.dir).is_empty());
    fs::write(case.dir.join("architecture.json"), "{").unwrap();
    assert!(chapters(&case.project, &case.dir).is_empty());

    let args: Vec<String> = ["report", "set", "../escape"].map(String::from).into();
    let error = crate::project::command(&case.project.root, &args, &mut &b""[..], &mut Vec::new()).unwrap_err();
    assert!(error.to_string().starts_with("usage: wyss-panel report guide"), "{error}");
}

#[test]
fn report_guide_names_everything_and_its_example_is_accepted() {
    for name in CHAPTERS {
        assert!(GUIDE.contains(&format!("`{name}`")), "{name}");
    }
    let example = GUIDE.split("```json").nth(1).unwrap().split("```").next().unwrap();
    let case = case();
    assert_eq!(case.set("architecture", &serde_json::from_str(example).unwrap()).unwrap(), (2, 1));
}

#[test]
fn report_says_which_chapters_quote_files_that_changed() {
    let case = case();
    let point = |file: &str, quote: &str| text(json!({"text": "Stated", "cite": {"file": file, "text": quote}}));
    case.set("overview", &point("src/main.rs", "serve(8080)")).unwrap();
    case.set("risks", &point("new.rs", "fn added()")).unwrap();
    let stale = || changed(&case.project, &chapters(&case.project, &case.dir));
    let kept = chapters(&case.project, &case.dir);
    let before = marks(&case.project, &kept);
    assert_eq!(stale(), [Vec::<String>::new(), vec![]]);

    assert!(changed_while(&case.project, &kept, || false).is_none(), "not said to be up to date");

    // Another line of the file is enough; the other chapter stays up to date.
    fs::write(case.project.root.join("src/main.rs"), "fn main() {\n    serve(8080);\n    stop();\n}\n").unwrap();
    assert_eq!(stale(), [vec!["src/main.rs".to_string()], vec![]]);
    assert_ne!(marks(&case.project, &kept), before);
    fs::remove_file(case.project.root.join("new.rs")).unwrap();
    assert_eq!(stale()[1], ["new.rs"]);

    let mut out = Vec::new();
    status(&case.project, &case.dir, &mut out).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("overview: review, changed files: src/main.rs\n"), "{out}");
    assert!(out.contains("api: not written\n"), "{out}");

    // What `show` prints is what `set` takes, and saving it again removes the mark.
    let mut shown = Vec::new();
    show(&case.project, &case.dir, "overview", &mut shown).unwrap();
    save(&case.dir, &case.project, "overview", &mut &shown[..]).unwrap();
    let marked = [b"\xef\xbb\xbf", &shown[..]].concat();
    save(&case.dir, &case.project, "overview", &mut &marked[..]).unwrap();
    assert_eq!(stale()[0], Vec::<String>::new());
    assert!(show(&case.project, &case.dir, "api", &mut Vec::new()).is_err());

    // A damaged chapter is not an absent one.
    fs::write(case.dir.join("risks.json"), "{").unwrap();
    let mut out = Vec::new();
    status(&case.project, &case.dir, &mut out).unwrap();
    assert!(String::from_utf8(out).unwrap().contains("risks: saved but not readable"));
}

#[test]
fn report_shows_nothing_longer_than_what_it_took() {
    let case = case();
    let mut graph = graph();
    graph["blocks"][0]["nodes"][0]["initial"] = json!(true);
    let api = json!({"blocks": [{"type": "api", "title": "API", "operations": [
        {"group": "g", "name": "n", "summary": "s", "cite": cite()}]}]});
    for (name, value) in [("architecture", graph), ("api", api), ("overview", text(json!({"text": "Inferred"})))] {
        case.set(name, &value).unwrap();
        let mut shown = Vec::new();
        show(&case.project, &case.dir, name, &mut shown).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&shown).unwrap(), value);
    }
}
