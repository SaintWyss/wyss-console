//! What a linked phone reads besides the terminals: the projects with their report, Arsenal and the
//! presets. Everything here only reads; what a phone starts goes through its launches.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};
use wyss_console::agentconfig::catalogue;
use wyss_console::arsenal::{self, store::Item};
use wyss_console::project::report::{self as kept, Block, Cite};
use wyss_console::project::{self, Project};

use crate::i18n::tr;
use crate::launches::{self, Kind, Launch};
use crate::report::{self, graph};

fn unknown() -> Value {
    json!({"code": "bad_request"})
}

/// The launches whose folder is a project of this computer.
fn all() -> Vec<(Launch, Project)> {
    let home = std::env::var("HOME").unwrap_or_default();
    let Some(folder) = launches::folder() else { return Vec::new() };
    let mut list = launches::read_folder(&folder, &launches::System::here()).launches;
    launches::order(&mut list, &home);
    list.into_iter().filter(|l| !l.update).filter_map(|l| detect(&l, &home).map(|project| (l, project))).collect()
}

fn detect(launch: &Launch, home: &str) -> Option<Project> {
    let directory = launches::resolve_directory(&launch.directory, home).ok()?;
    project::detect(Path::new(&directory)).filter(|p| p.has_git)
}

/// The project a launch opens now.
pub fn root(launch: &Launch) -> Option<std::path::PathBuf> {
    detect(launch, &std::env::var("HOME").unwrap_or_default()).map(|p| p.root)
}

/// The chapter whose first drawing stands for the project in the phone.
const MAP: &str = "architecture";

fn written(chapters: &[kept::Chapter]) -> Option<u64> {
    chapters.iter().map(|c| c.written_at).max()
}

fn chapters(project: &Project) -> Vec<kept::Chapter> {
    kept::path(project).map(|dir| kept::chapters(project, &dir)).unwrap_or_default()
}

/// The phone waits fifteen seconds for the whole list: on a slow disk it goes without what changed.
const COMPARING: std::time::Duration = std::time::Duration::from_secs(5);

pub fn projects() -> Value {
    let start = std::time::Instant::now();
    all().iter().map(|(l, p)| {
        let chapters = chapters(p);
        json!({
            "id": l.id, "name": l.name, "root": p.root, "written_at": written(&chapters),
            // How many chapters quote code that is not as it was, and whether there is a drawing of the project.
            "changed": kept::changed_while(p, &chapters, || start.elapsed() < COMPARING)
                .map(|all| all.iter().filter(|files| !files.is_empty()).count()),
            "map": chapters.iter().any(|c| c.name == MAP && c.blocks.iter().any(|b| matches!(b, Block::Graph(_)))),
        })
    }).collect()
}

fn find(id: &str) -> Result<(Launch, Project), Value> {
    all().into_iter().find(|(l, _)| l.id == id).ok_or_else(unknown)
}

pub fn project(id: &str) -> Result<Value, Value> {
    let (launch, project) = find(id)?;
    let chapters = chapters(&project);
    let changed = kept::changed(&project, &chapters);
    let (agent, items) = match &launch.kind {
        Kind::Session { agent, preset, .. } => (Some(agent.name()), preset.as_deref().and_then(|name| selection(name, agent.id(), &project.root))),
        Kind::Commands { .. } => (None, None),
    };
    Ok(json!({
        "id": launch.id, "name": launch.name, "root": project.root, "agent": agent,
        "full_access": launch.full_access(), "written_at": written(&chapters),
        "chapters": chapters.iter().zip(&changed).map(|(c, files)| json!({
            "id": c.name, "name": report::chapter_name(&c.name), "review": !files.is_empty(),
        })).collect::<Vec<_>>(),
        // What to ask its agent; nothing when the report is up to date.
        "request": agent.and_then(|_| report::request_for(&project.root)),
        "items": items,
    }))
}

fn place(cite: Option<&Cite>) -> Option<String> {
    cite.map(|c| format!("{}:{}", c.file, c.line))
}

/// A chapter as the phone shows it: graphs already drawn, quotations as places.
pub fn chapter(id: &str, name: &str) -> Result<Value, Value> {
    let (_, project) = find(id)?;
    let chapter = chapters(&project).into_iter().find(|c| c.name == name).ok_or_else(unknown)?;
    Ok(json!({"name": report::chapter_name(name), "root": project.root, "blocks": chapter.blocks.iter().map(|b| block(b, name == "states")).collect::<Vec<_>>()}))
}

fn block(block: &Block, states: bool) -> Value {
    match block {
        Block::Text(b) => json!({"type": "text", "title": b.title, "paragraph": b.paragraph,
            "points": b.points.iter().map(|p| json!({"text": p.text, "cite": place(p.cite.as_ref())})).collect::<Vec<_>>()}),
        Block::Table(b) => json!({"type": "table", "title": b.title, "columns": b.columns,
            "rows": b.rows.iter().map(|r| json!({"cells": r.cells, "cite": place(r.cite.as_ref())})).collect::<Vec<_>>()}),
        Block::Graph(b) => json!({"type": "drawing", "title": b.title, "svg": graph::graph_svg(b, states)}),
        Block::Sequence(b) => json!({"type": "drawing", "title": b.title, "svg": graph::sequence_svg(b)}),
        Block::Api(b) => json!({"type": "api", "title": b.title, "protocol": b.protocol,
            "operations": b.operations.iter().map(|o| json!({
                "group": o.group, "name": o.name, "summary": o.summary, "parameters": o.parameters,
                "response": o.response, "errors": o.errors, "cite": place(Some(&o.cite)),
            })).collect::<Vec<_>>()}),
        Block::Colors(b) => json!({"type": "colors", "title": b.title,
            "colors": b.colors.iter().map(|c| json!({"name": c.name, "value": c.value})).collect::<Vec<_>>()}),
    }
}

type Known = BTreeMap<String, arsenal::store::Summary>;
/// The skills each agent has, read once; `None` when its folders could not be read.
type Installed = BTreeMap<String, Option<BTreeSet<String>>>;

fn known(store: &arsenal::store::Store) -> Known {
    store.list().unwrap_or_default().into_iter().filter(|s| s.kind == "skill").map(|s| (s.id.clone(), s)).collect()
}

/// The skills of a preset and whether its agent has them now: one that is not installed does not load.
fn items(known: &Known, chosen: &[Item], root: Option<&Path>, installed: &mut Installed) -> Vec<Value> {
    let mut list: Vec<(String, Value)> = chosen.iter().filter_map(|item| {
        let entry = known.get(&item.capability)?;
        let names = installed.entry(entry.provider.clone()).or_insert_with(|| {
            let project = root.and_then(catalogue::validate_project_process);
            catalogue::launch_scan_process(project, &entry.provider).map(|scan| scan.skills.into_iter().map(|s| s.name).collect())
        });
        // Folders that could not be read say nothing about it.
        let here = names.as_ref().map(|names| names.contains(&entry.name));
        Some((entry.name.clone(), json!({"name": entry.name, "installed": here})))
    }).collect();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    list.dedup_by(|a, b| a.0 == b.0);
    list.into_iter().map(|(_, value)| value).collect()
}

fn selection(name: &str, provider: &str, root: &Path) -> Option<Vec<Value>> {
    let store = arsenal::open_read_only().ok()?;
    let found = store.selections().ok()?.into_iter().find(|s| s.name == name && s.provider == provider)?;
    Some(items(&known(&store), &found.items, Some(root), &mut Installed::new()))
}

pub fn presets() -> Result<Value, Value> {
    let failed = |_| json!({"code": "refused", "text": tr("the Arsenal library could not be read")});
    // A computer that never saved one has no library yet.
    if arsenal::environment::directory().is_none_or(|dir| !dir.join("arsenal.sqlite").exists()) {
        return Ok(json!({"presets": [], "projects": []}));
    }
    let store = arsenal::open_read_only().map_err(failed)?;
    let (known, mut installed) = (known(&store), Installed::new());
    let own: Vec<Value> = store.presets().map_err(failed)?.into_iter()
        .map(|p| json!({"id": p.id, "name": p.name, "description": p.description, "items": items(&known, &p.items, None, &mut installed)})).collect();
    let selections = store.selections().map_err(failed)?;
    let projects: Vec<Value> = all().iter().filter_map(|(l, _)| {
        let Kind::Session { agent, preset: Some(name), .. } = &l.kind else { return None };
        let found = selections.iter().find(|s| s.name == *name && s.provider == agent.id())?;
        Some(json!({"id": l.id, "name": l.name, "count": found.items.iter().filter_map(|i| known.get(&i.capability)).map(|s| &s.name).collect::<BTreeSet<_>>().len()}))
    }).collect();
    Ok(json!({"presets": own, "projects": projects}))
}
