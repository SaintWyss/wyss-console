use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use wyss_console::native::launch_home::PluginDetail;
use wyss_console::{
    agentconfig::{
        self, catalogue,
        guide::{Guide, Places as GuidePlaces},
    },
    arsenal::{
        tree,
        self, data, environment,
        role_instructions::{self, Choice},
        roles,
        store::{Item, Selection, SelectionInput, Store},
    },
    launch::{self, Kind, Launch, Places, SaveRefusal, SaveRequest},
    native::{
        launch_home::{HomeSpec, HookOption, Options, Owner},
        launch_home_codex::{self, CodexHomeSpec, CodexOptions, CodexOwner},
    },
};

pub const CLAUDE: &str = "claude_code";
pub const CODEX: &str = "codex";

pub const GENERAL_FIELDS: [&str; 5] = [
    crate::t!("Application"),
    crate::t!("Working directory"),
    crate::t!("Permissions"),
    crate::t!("Project instructions"),
    crate::t!("Global instructions"),
];

pub fn tabs(agent: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    [
        ("general", crate::t!("General")),
        ("skills", crate::t!("Skills")),
        ("mcp", "MCP"),
        ("hooks", crate::t!("Hooks")),
        ("summary", crate::t!("Summary")),
    ]
    .into_iter()
    .filter(move |(id, _)| *id != "mcp" || matches!(agent, CLAUDE | CODEX))
}

pub fn permission_label(id: &str) -> &'static str {
    match id {
        "ask" => crate::t!("Ask before acting"),
        "read_only" => crate::t!("Read only"),
        "edits" => crate::t!("Accept edits"),
        "bypass" => crate::t!("Full access"),
        _ => crate::t!("As configured"),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum CommandSection {
    Options,
    Commands,
}

pub fn command_sections(has_recipe: bool) -> impl Iterator<Item = CommandSection> {
    has_recipe
        .then_some(CommandSection::Options)
        .into_iter()
        .chain([CommandSection::Commands])
}

pub fn groups<'a>(launches: &'a [Launch], query: &str) -> (Vec<&'a Launch>, Vec<&'a Launch>) {
    let query = query.trim().to_lowercase();
    launches
        .iter()
        .filter(|entry| entry.name.to_lowercase().contains(&query))
        .partition(|entry| matches!(entry.kind, Kind::Commands { .. }))
}

#[cfg(test)]
#[test]
fn groups_filter_cached_launches_without_changing_group_order() {
    let launches = [
        Launch {
            id: "agent-1".into(),
            name: "Review Alpha".into(),
            directory: "/absent".into(),
            kind: Kind::Session {
                agent: CLAUDE.into(),
                permission: None,
                before: vec![],
                preset: None,
            },
        },
        Launch {
            id: "cmd".into(),
            name: "System Review".into(),
            directory: "/absent".into(),
            kind: Kind::Commands {
                commands: vec![],
                variants: vec![],
                active: None,
                template: None,
            },
        },
        Launch {
            id: "agent-2".into(),
            name: "Review Beta".into(),
            directory: "/absent".into(),
            kind: Kind::Session {
                agent: CODEX.into(),
                permission: None,
                before: vec![],
                preset: None,
            },
        },
    ];
    let (commands, agents) = groups(&launches, "  rEVIEW ");
    assert_eq!(commands, [&launches[1]]);
    assert_eq!(agents, [&launches[0], &launches[2]]);
    assert_eq!(groups(&launches, "beta").1, [&launches[2]]);
    assert_eq!(groups(&launches, "missing"), (vec![], vec![]));
}

pub fn permissions(agent: &str) -> impl Iterator<Item = &'static str> {
    launch::PERMISSIONS
        .into_iter()
        .filter(move |permission| matches!(agent, CLAUDE | CODEX) || *permission != "edits")
}

pub fn project_choice(index: u32, text: String) -> Choice {
    match index {
        1 => Choice::Exclude { role: text },
        2 => Choice::Role { role: text },
        _ => Choice::Load,
    }
}

pub fn set_off(values: &mut Vec<String>, key: &str, enabled: bool) {
    values.retain(|value| value != key);
    if !enabled {
        values.push(key.to_owned());
    }
}

pub fn set_skill(items: &mut Vec<Item>, id: &str, on: bool) {
    if on && !items.iter().any(|item| item.capability == id) {
        items.push(Item {
            capability: id.to_owned(),
            revision: None,
        });
    } else if !on {
        items.retain(|item| item.capability != id);
    }
}

pub fn set_mcp(spec: &mut HomeSpec, servers: &[String], keys: &[String], enabled: bool) {
    let mut kept = spec.mcp.clone().unwrap_or_default();
    let mut seen = spec.mcp_seen.clone().unwrap_or_default();
    for name in servers {
        if spec.mcp_enabled(name) {
            set_off(&mut kept, name, false);
        }
    }
    for key in keys {
        set_off(&mut kept, key, !enabled);
    }
    for name in servers {
        set_off(&mut seen, name, false);
    }
    spec.mcp = Some(kept);
    spec.mcp_seen = Some(seen);
}

const HOOK_EVENTS: [&str; 3] = ["SessionStart", "PreToolUse", "PostToolUse"];

pub fn event_label(event: &str) -> &str {
    use crate::t;
    match event {
        "SessionStart" => t!("When the session starts"),
        "PreToolUse" => t!("Before using a tool"),
        "PostToolUse" => t!("After using a tool"),
        "PostToolUseFailure" => t!("After a tool fails"),
        "UserPromptSubmit" => t!("Before a message is sent"),
        "PermissionRequest" => t!("When permission is requested"),
        "Notification" => t!("When a notification arrives"),
        "Stop" => t!("When the agent stops"),
        "SubagentStart" => t!("When an agent starts"),
        "SubagentStop" => t!("When an agent stops"),
        "PreCompact" => t!("Before the conversation is compacted"),
        "SessionEnd" => t!("When the session ends"),
        "TeammateIdle" => t!("When a teammate is idle"),
        "TaskCompleted" => t!("When a task completes"),
        "ConfigChange" => t!("When configuration changes"),
        "WorktreeCreate" => t!("When a worktree is created"),
        "WorktreeRemove" => t!("When a worktree is removed"),
        "InstructionsLoaded" => t!("When instructions are loaded"),
        "" => "Unknown",
        _ => event,
    }
}

fn hook_label(command: &str) -> &str {
    command
        .split(|ch: char| ch.is_whitespace() || matches!(ch, '\'' | '"'))
        .rev()
        .find(|part| {
            [".sh", ".py", ".js", ".mjs"]
                .iter()
                .any(|ext| part.ends_with(ext))
        })
        .and_then(|path| path.rsplit(std::path::is_separator).next())
        .unwrap_or_else(|| command.trim())
}

type HookRows = Vec<(String, Vec<HookOption>)>;

pub fn hooks(entries: &[HookOption]) -> Vec<(String, HookRows)> {
    let mut events = BTreeMap::<String, HookRows>::new();
    for hook in entries {
        let event = if hook.event.is_empty() {
            "Unknown"
        } else {
            &hook.event
        };
        let script = hook_label(&hook.command);
        let rows = events.entry(event.into()).or_default();
        if let Some((_, grouped)) = rows.iter_mut().find(|(name, _)| name == script) {
            grouped.push(hook.clone());
        } else {
            rows.push((script.into(), vec![hook.clone()]));
        }
    }
    let mut events = events.into_iter().collect::<Vec<_>>();
    events.sort_by_key(|(event, _)| {
        HOOK_EVENTS
            .iter()
            .position(|name| name == event)
            .unwrap_or(HOOK_EVENTS.len())
    });
    events
}

pub fn fixed_hooks(options: &CodexOptions) -> Vec<HookOption> {
    options
        .config_hooks
        .iter()
        .map(|hook| HookOption {
            key: String::new(),
            event: hook.event.clone(),
            matcher: hook.matcher.clone(),
            command: hook.command.clone(),
        })
        .collect()
}

#[derive(Clone, Default)]
struct Initial {
    claude: HomeSpec,
    codex: CodexHomeSpec,
    project: Option<Choice>,
}

#[derive(Clone)]
pub struct Draft {
    pub id: Option<String>,
    pub name: String,
    pub directory: String,
    pub agent: String,
    pub role: String,
    pub permission: Option<String>,
    pub before: Vec<String>,
    pub selection: Option<Selection>,
    pub items: Vec<Item>,
    initial_items: Vec<Item>,
    initial: Initial,
    baseline: Option<Box<Draft>>,
    pub claude: HomeSpec,
    pub codex: CodexHomeSpec,
    pub project: Choice,
}

impl Draft {
    pub fn basic(places: &Places, launch: Option<&Launch>, agent: &str) -> Self {
        let mut draft = Self {
            id: None,
            name: String::new(),
            directory: places.home.to_string_lossy().into_owned(),
            agent: agent.into(),
            role: roles::DEFAULT_ROLE.into(),
            permission: None,
            before: vec![],
            selection: None,
            items: vec![],
            initial_items: vec![],
            initial: Initial::default(),
            baseline: None,
            claude: HomeSpec::default(),
            codex: CodexHomeSpec::default(),
            project: Choice::Load,
        };
        if let Some(Launch {
            id,
            name,
            directory,
            kind:
                Kind::Session {
                    agent,
                    permission,
                    before,
                    ..
                },
        }) = launch
        {
            draft.id = Some(id.clone());
            draft.name.clone_from(name);
            draft.directory.clone_from(directory);
            draft.agent.clone_from(agent);
            draft.permission.clone_from(permission);
            draft.before.clone_from(before);
        }
        draft
    }

    pub fn load(
        places: &Places,
        launch: Option<&Launch>,
        agent: &str,
        store: Option<&Store>,
        live_skills: &BTreeSet<String>,
    ) -> Result<Self, String> {
        let dir = environment::directory().ok_or("Arsenal directory unavailable")?;
        let selections = store
            .map(Store::selections)
            .transpose()
            .map_err(|e| format!("{e:?}"))?
            .unwrap_or_default();
        let mut draft = Self::basic(places, launch, agent);
        if let Some(Launch {
            id,
            kind: Kind::Session { agent, preset, .. },
            ..
        }) = launch
        {
            draft.role = roles::read(&dir)
                .assigned
                .remove(id)
                .unwrap_or_else(|| roles::DEFAULT_ROLE.into());
            if let Some(preset) = preset {
                let selection = selections
                    .into_iter()
                    .find(|selection| selection.name == *preset && selection.provider == *agent)
                    .ok_or("The launch's Arsenal preset could not be read")?;
                draft.project =
                    role_instructions::get(&dir, &selection.id).map_err(|e| e.to_string())?;
                if agent == CLAUDE {
                    draft.claude = environment::get(&dir, &selection.id)
                        .map_err(|e| e.to_string())?
                        .unwrap_or_default();
                } else {
                    draft.codex = environment::codex::get(&dir, &selection.id)
                        .map_err(|e| e.to_string())?
                        .unwrap_or_default();
                }
                draft.items.clone_from(&selection.items);
                draft.selection = Some(selection);
            }
        }
        if draft.selection.is_none() {
            draft.items = all_items(store, &draft.agent, live_skills)?;
        }
        // Without a selection every installed skill loads: the draft says so by name, so saving a
        // selection keeps them all but the ones switched off.
        if draft.selection.is_none() {
            let installed = installed_skills(places, &draft.agent, Path::new(&draft.directory))?;
            *draft.kept_mut() = installed.into_iter().collect();
        }
        draft.initial_items.clone_from(&draft.items);
        draft.initial = Initial {
            claude: draft.claude.clone(),
            codex: draft.codex.clone(),
            project: Some(draft.project.clone()),
        };
        draft.baseline = Some(Box::new(draft.clone()));
        Ok(draft)
    }

    /// Installed skills this launch keeps on by name, without a library copy.
    pub fn kept(&self) -> &[String] {
        if self.agent == CLAUDE { &self.claude.skills_on } else { &self.codex.skills_on }
    }

    fn kept_mut(&mut self) -> &mut Vec<String> {
        if self.agent == CLAUDE { &mut self.claude.skills_on } else { &mut self.codex.skills_on }
    }

    pub fn keep_skill(&mut self, name: &str, on: bool) {
        let kept = self.kept_mut();
        if !on {
            kept.retain(|own| own != name);
        } else if !kept.iter().any(|own| own == name) {
            kept.push(name.to_owned());
            kept.sort();
        }
    }

    /// Turns a skill on or off by its name, whether a library copy or the name stands for it.
    pub fn set_named(&mut self, name: &str, copies: &BTreeSet<String>, on: bool) {
        if !on {
            self.items.retain(|item| !copies.contains(&item.capability));
            self.keep_skill(name, false);
        } else if !self.items.iter().any(|item| copies.contains(&item.capability)) {
            self.keep_skill(name, true);
        }
    }

    pub fn set_skill(&mut self, id: &str, on: bool) {
        set_skill(&mut self.items, id, on);
        if on
            && let Some(item) = self.items.iter_mut().find(|item| item.capability == id)
            && let Some(pin) = self
                .selection
                .as_ref()
                .and_then(|selection| selection.items.iter().find(|item| item.capability == id))
        {
            item.revision = pin.revision;
        }
    }

    pub fn can_save(&self) -> bool {
        Path::new(&self.directory).is_absolute()
            && !launch::slug(&self.name).is_empty()
            && self.name.trim().len() <= launch::MAX_NAME
            && self.before.is_empty()
            && match &self.project {
                Choice::Role { role } => {
                    !role.is_empty() && role.len() <= 64 * 1024 && !role.contains('\0')
                }
                Choice::Exclude { role } => role.len() <= 64 * 1024 && !role.contains('\0'),
                Choice::Load => true,
            }
    }

    pub fn dirty(&self) -> bool {
        self.baseline.as_ref().is_some_and(|saved| {
            self.name != saved.name
                || self.directory != saved.directory
                || self.agent != saved.agent
                || self.permission != saved.permission
                || self.selection != saved.selection
                || self.items.len() != saved.items.len()
                || self.items.iter().any(|item| !saved.items.contains(item))
                || self.claude != saved.claude
                || self.codex != saved.codex
                || self.project != saved.project
        })
    }

    #[cfg(test)]
    pub fn uses_global(&self) -> bool {
        self.selection.is_none() && !self.needs_selection()
    }

    fn needs_selection(&self) -> bool {
        self.items != self.initial_items
            || &self.project != self.initial.project.as_ref().unwrap_or(&Choice::Load)
            || if self.agent == CLAUDE {
                self.claude != self.initial.claude
            } else {
                self.codex != self.initial.codex
            }
    }
}

pub struct SkillSources(BTreeMap<String, Option<String>>);

impl SkillSources {
    pub fn read(
        (guide, places): &(Guide, GuidePlaces),
        agent: &str,
        directory: &Path,
        home: &Path,
    ) -> Result<Self, &'static str> {
        if !matches!(agent, CLAUDE | CODEX) {
            return Ok(Self(BTreeMap::new()));
        }
        let switches =
            catalogue::skill_switches_process(agent, directory).map_err(|error| error.as_str())?;
        let entries = guide
            .entries
            .iter()
            .filter(|entry| entry.tool == agent && entry.kind == "skill");
        let sources = entries
            .filter_map(|entry| {
                if entry.set == "system:codex" && !switches.bundled_skills_enabled() {
                    return None;
                }
                let origin = entry.origin.strip_prefix("~/").map_or_else(
                    || std::path::PathBuf::from(&entry.origin),
                    |relative| home.join(relative),
                );
                let file = origin.join("SKILL.md");
                if let Some(plugin) = places.plugin_id(&entry.id) {
                    return (switches.plugin_enabled(plugin)
                        && (agent == CLAUDE || switches.skill_enabled(&entry.name, &file)))
                    .then(|| (entry.id.clone(), Some(plugin.to_owned())));
                }
                let name = if entry.set == "account:claude_code" {
                    format!(
                        "{}{}",
                        wyss_console::native::launch_home::ACCOUNT_PREFIX,
                        entry.name
                    )
                } else {
                    entry.name.clone()
                };
                switches
                    .skill_enabled(&name, &file)
                    .then(|| (entry.id.clone(), None))
            })
            .collect();
        Ok(Self(sources))
    }
}

pub fn live_skill_ids(
    guide: &Guide,
    sources: &SkillSources,
    library: &[arsenal::store::Summary],
) -> BTreeSet<String> {
    let installed = guide
        .entries
        .iter()
        .filter(|entry| {
            entry.kind == "skill"
                && entry.unreadable != Some("no_skill_file")
                && matches!(sources.0.get(&entry.id), Some(None))
        })
        .map(|entry| (entry.tool, entry.name.as_str(), entry.origin.as_str()))
        .collect::<BTreeSet<_>>();
    library
        .iter()
        .filter(|item| {
            item.kind == "skill"
                && installed.contains(&(
                    item.provider.as_str(),
                    item.name.as_str(),
                    item.origin.as_str(),
                ))
        })
        .map(|item| item.id.clone())
        .collect()
}

fn all_items(
    store: Option<&Store>,
    agent: &str,
    live_skills: &BTreeSet<String>,
) -> Result<Vec<Item>, String> {
    let mut skill_names = BTreeSet::new();
    Ok(store
        .map(Store::list)
        .transpose()
        .map_err(|e| format!("{e:?}"))?
        .unwrap_or_default()
        .into_iter()
        .filter(|item| {
            item.provider == agent
                && (item.kind == "agent"
                    || (live_skills.contains(&item.id) && skill_names.insert(item.name.clone())))
        })
        .map(|item| Item {
            capability: item.id,
            revision: None,
        })
        .collect())
}

pub fn change_agent(
    draft: &mut Draft,
    store: Option<&Store>,
    agent: &str,
    live_skills: &BTreeSet<String>,
    installed: BTreeSet<String>,
) -> Result<(), String> {
    let items = all_items(store, agent, live_skills)?;
    draft.agent = agent.into();
    draft.permission = draft
        .permission
        .take()
        .filter(|value| permissions(agent).any(|p| p == value));
    draft.selection = None;
    draft.initial_items.clone_from(&items);
    draft.items = items;
    draft.claude = HomeSpec::default();
    draft.codex = CodexHomeSpec::default();
    draft.project = Choice::Load;
    draft.initial = Initial::default();
    // The other agent loads everything it has installed, the same as a launch just opened.
    *draft.kept_mut() = installed.into_iter().collect();
    draft.initial.claude = draft.claude.clone();
    draft.initial.codex = draft.codex.clone();
    Ok(())
}

struct Known<'a>(&'a [Selection]);

impl launch::Known for Known<'_> {
    fn presets(&self, agent: &str) -> Result<Vec<String>, String> {
        Ok(self
            .0
            .iter()
            .filter(|selection| selection.provider == agent)
            .map(|selection| selection.name.clone())
            .collect())
    }
}

fn selection_items(places: &Places, draft: &Draft) -> Result<Vec<Item>, String> {
    if draft.selection.is_some() {
        return Ok(draft.items.clone());
    }
    let guide = agentconfig::guide::scan_process()
        .filter(|(guide, _)| !guide.truncated)
        .ok_or(crate::t!("Could not check what can load."))?;
    if draft.items.is_empty() {
        return Ok(Vec::new());
    }
    let store = arsenal::open_read_only().map_err(|e| format!("{e:?}"))?;
    let library = store.list().map_err(|e| format!("{e:?}"))?;
    let sources = SkillSources::read(
        &guide,
        &draft.agent,
        Path::new(&draft.directory),
        &places.home,
    )
    .map_err(|_| crate::t!("Could not check what can load."))?;
    let mut live = live_skill_ids(&guide.0, &sources, &library);
    live.extend(
        library
            .into_iter()
            .filter(|item| item.kind == "agent")
            .map(|item| item.id),
    );
    Ok(draft
        .items
        .iter()
        .filter(|item| live.contains(&item.capability))
        .cloned()
        .collect())
}

pub fn save(places: &Places, draft: &Draft) -> Result<Launch, String> {
    if draft.id.as_deref().is_some_and(launch::is_fixed) {
        return Err(launch::FIXED_REFUSAL.into());
    }
    let id = launch::slug(&draft.name);
    let replace = draft.id.as_deref() == Some(&id);
    if id.is_empty() || draft.name.trim().len() > launch::MAX_NAME {
        return Err("Invalid launch name".into());
    }
    if !replace && std::fs::symlink_metadata(places.folder.join(format!("{id}.toml"))).is_ok() {
        return Err("A launch with that name already exists".into());
    }
    if !replace && draft.id.is_some() && !draft.before.is_empty() {
        return Err("This launch has startup commands and cannot be renamed here".into());
    }
    if matches!(draft.agent.as_str(), CLAUDE | CODEX) {
        catalogue::skill_switches_process(&draft.agent, Path::new(&draft.directory))
            .map_err(|_| crate::t!("Could not check what can load."))?;
    }
    let directory = environment::directory().ok_or("Arsenal directory unavailable")?;
    let current = draft.selection.as_ref();
    let mut selections = Vec::new();
    let preset = if draft.needs_selection() {
        let items = selection_items(places, draft)?;
        let (mut store, _) = arsenal::open().map_err(|e| format!("{e:?}"))?;
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let name = format!("Workspace-{id}-{}", &suffix[..12]);
        // A preset Workspace made for this launch alone is updated where it stands, with its name
        // (launches store the name). A shared or hand-made preset is never rewritten: a copy is made.
        let listing = launch::list_for_editor(places).ok();
        let in_place = current.filter(|selection| {
            listing
                .as_ref()
                .is_some_and(|l| owned_by(selection, draft.id.as_deref(), &l.launches))
        });
        let target = store
            .save_selection(&SelectionInput {
                id: in_place.map(|selection| selection.id.clone()),
                name: in_place.map_or(name, |selection| selection.name.clone()),
                provider: draft.agent.clone(),
                items,
                composites: current
                    .map(|selection| selection.composites.clone())
                    .unwrap_or_default(),
            })
            .map_err(|e| format!("{e:?}"))?;
        if draft.agent == CLAUDE {
            environment::set(&directory, &target.id, &draft.claude).map_err(|e| e.to_string())?;
        } else {
            environment::codex::set(&directory, &target.id, &draft.codex)
                .map_err(|e| e.to_string())?;
        }
        role_instructions::set(&directory, &target.id, &draft.project)
            .map_err(|e| e.to_string())?;
        let name = target.name.clone();
        selections.push(target);
        Some(name)
    } else if let Some(current) = current {
        let store = arsenal::open_read_only().map_err(|e| format!("{e:?}"))?;
        selections = store.selections().map_err(|e| format!("{e:?}"))?;
        Some(current.name.clone())
    } else {
        None
    };
    let saved = launch::save_session(
        places,
        &SaveRequest {
            name: draft.name.trim().into(),
            directory: draft.directory.clone(),
            agent: draft.agent.clone(),
            permission: draft.permission.clone(),
            preset,
            replace,
        },
        &Known(&selections),
        &draft.before,
    )
    .map_err(|error| match error {
        SaveRefusal::Exists => "A launch with that name already exists".into(),
        SaveRefusal::Invalid(message) => message,
    })?;
    // The owner chose everything this file says here, full access included, so its text is
    // approved. `before` commands are not shown in this editor: a file with them stays to be
    // approved, with the commands in view, when it is opened.
    if draft.before.is_empty()
        && let Ok(text) = std::fs::read_to_string(places.folder.join(format!("{}.toml", saved.id)))
        && let Some(approvals) = launch::Approvals::from_env()
    {
        let _ = approvals.approve(&launch::approval_print(&text, &saved.directory));
    }
    roles::write(
        &directory,
        roles::Change::Assign {
            launch: saved.id.clone(),
            role: draft.role.clone(),
        },
    )
    .map_err(|e| format!("{e:?}"))?;
    if let Some(old) = &draft.id
        && *old != saved.id
    {
        launch::delete(places, old)?;
        roles::write(
            &directory,
            roles::Change::Forget {
                launch: old.clone(),
            },
        )
        .map_err(|e| format!("{e:?}"))?;
    }
    Ok(saved)
}

/// True when Workspace made `selection` and no launch other than `except` uses it.
fn owned_by(selection: &Selection, except: Option<&str>, launches: &[Launch]) -> bool {
    selection.name.starts_with("Workspace-")
        && !launches.iter().any(|launch| {
            Some(launch.id.as_str()) != except
                && matches!(&launch.kind, Kind::Session { agent, preset: Some(name), .. }
                    if *name == selection.name && *agent == selection.provider)
        })
}

pub type Inventory = (Options, CodexOptions);

pub fn inventory(home: &Path) -> Inventory {
    (
        wyss_console::native::launch_home::options(&Owner::from_home(home)),
        launch_home_codex::options(&CodexOwner::from_process(home)),
    )
}

impl Draft {
    pub fn account_skill_exclusions(&self) -> &[String] {
        if self.agent == CLAUDE {
            &self.claude.account_skills_off
        } else {
            &self.codex.account_skills_off
        }
    }

    pub fn set_account_skill(&mut self, name: &str, on: bool) {
        let off = if self.agent == CLAUDE {
            &mut self.claude.account_skills_off
        } else {
            &mut self.codex.account_skills_off
        };
        set_off(off, name, on);
    }

    pub fn hook_exclusions(&self) -> &[String] {
        if self.agent == CLAUDE {
            &self.claude.hooks_off
        } else {
            &self.codex.hooks_off
        }
    }

    pub fn set_hooks(&mut self, entries: &[HookOption], on: bool) {
        let off = if self.agent == CLAUDE {
            &mut self.claude.hooks_off
        } else {
            &mut self.codex.hooks_off
        };
        for entry in entries {
            set_off(off, &entry.key, on);
        }
    }
}

pub fn hook_counts(draft: &Draft, groups: &[(String, HookRows)]) -> (usize, usize) {
    let rows = groups.iter().flat_map(|(_, rows)| rows);
    (
        rows.clone()
            .filter(|(_, hooks)| {
                hooks.iter().all(|hook| {
                    wyss_console::native::launch_home::hook_locked(&hook.command)
                        || !draft.hook_exclusions().contains(&hook.key)
                })
            })
            .count(),
        rows.count(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_update_exposes_commands_below_options() {
        use CommandSection::{Commands, Options};

        assert_eq!(
            command_sections(true).collect::<Vec<_>>(),
            [Options, Commands]
        );
        assert_eq!(command_sections(false).collect::<Vec<_>>(), [Commands]);
    }

    #[test]
    fn edits_is_available_for_both_providers() {
        assert!(permissions(CLAUDE).any(|p| p == "edits"));
        assert!(permissions(CODEX).any(|p| p == "edits"));
    }

    #[test]
    fn only_a_private_workspace_preset_is_updated_in_place() {
        let selection = |name: &str| Selection {
            id: "id".into(),
            name: name.into(),
            provider: CODEX.into(),
            items: vec![],
            composites: vec![],
            created_at: 0,
            updated_at: 0,
        };
        let launch = |id: &str, preset: &str, agent: &str| Launch {
            id: id.into(),
            name: id.into(),
            directory: "/".into(),
            kind: Kind::Session {
                agent: agent.into(),
                permission: None,
                before: vec![],
                preset: Some(preset.into()),
            },
        };
        let mine = selection("Workspace-a-123");
        assert!(owned_by(&mine, Some("a"), &[launch("a", "Workspace-a-123", CODEX)]));
        assert!(!owned_by(&mine, Some("a"), &[launch("b", "Workspace-a-123", CODEX)]));
        assert!(owned_by(&mine, Some("a"), &[launch("b", "Workspace-a-123", CLAUDE)]));
        assert!(!owned_by(&selection("Estudio"), Some("a"), &[]));
    }

    #[test]
    fn instructions_keep_custom_text() {
        assert_eq!(
            project_choice(2, "Guide".into()),
            Choice::Role {
                role: "Guide".into()
            }
        );
        assert_eq!(project_choice(0, "Unused".into()), Choice::Load);
    }

    #[test]
    fn skill_toggle_preserves_pinned_revision() {
        let mut items = vec![Item {
            capability: "a".into(),
            revision: Some(2),
        }];
        set_skill(&mut items, "a", true);
        assert_eq!(items[0].revision, Some(2));
        set_skill(&mut items, "a", false);
        assert!(items.is_empty());
    }

    #[test]
    fn mcp_keeps_global_configuration_until_first_change() {
        let mut spec = HomeSpec::default();
        assert_eq!(spec.mcp, None);
        set_mcp(
            &mut spec,
            &["local".into(), "npm".into()],
            &["local".into()],
            false,
        );
        assert_eq!(spec.mcp, Some(vec!["npm".into()]));
        assert!(spec.mcp_is_new("added"));
        assert!(spec.mcp_enabled("added"));
        assert!(!spec.mcp_enabled("local"));
        set_mcp(
            &mut spec,
            &["local".into(), "npm".into(), "added".into()],
            &["added".into()],
            false,
        );
        assert!(!spec.mcp_is_new("added"));
        assert!(!spec.mcp_enabled("added"));
    }

    #[test]
    fn hooks_group_the_same_script_within_each_event() {
        let entries = ["SessionStart", "PreToolUse", "PreToolUse"].map(|event| HookOption {
            key: event.into(),
            event: event.into(),
            matcher: String::new(),
            command: format!("bash first.sh hook.sh {event}"),
        });
        let groups = hooks(&entries);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].0, "SessionStart");
        assert_eq!(groups[0].1[0].0, "hook.sh");
        assert_eq!(groups[0].1[0].1.len(), 1);
        assert_eq!(groups[1].1[0].1.len(), 2);
    }

    #[test]
    fn launch_editor_uses_installed_tab_order_and_general_fields() {
        let ids = |agent| tabs(agent).map(|(id, _)| id).collect::<Vec<_>>();
        assert_eq!(
            ids(CLAUDE),
            ["general", "skills", "mcp", "hooks", "summary"]
        );
        assert_eq!(
            ids(CODEX),
            ["general", "skills", "mcp", "hooks", "summary"]
        );
        assert_eq!(
            GENERAL_FIELDS,
            [
                "Application",
                "Working directory",
                "Permissions",
                "Project instructions",
                "Global instructions"
            ]
        );
    }

    #[test]
    #[cfg_attr(windows, ignore = "a fixture of Linux: a shell script, a POSIX path or permission bits")]
    fn workspace_save_and_reload_in_private_xdg_configuration() {
        let root = std::env::temp_dir().join(format!("workspace-{}", uuid::Uuid::new_v4()));
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        let result = command
            .args(["--exact", "workspace::model::tests::round_trip_child"])
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_CACHE_HOME", root.join("cache"))
            .env("XDG_RUNTIME_DIR", root.join("run"))
            .env("CODEX_HOME", root.join("codex"))
            .env("WYSS_WORKSPACE_ROUND_TRIP", &root)
            .output()
            .unwrap();
        if root.exists() {
            std::fs::remove_dir_all(&root).unwrap();
        }
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
    }

    #[test]
    #[cfg_attr(windows, ignore = "a fixture of Linux: a shell script, a POSIX path or permission bits")]
    fn round_trip_child() {
        let Some(root) = std::env::var_os("WYSS_WORKSPACE_ROUND_TRIP").map(std::path::PathBuf::from) else {
            return;
        };
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        assert!(
            root.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.strip_prefix("workspace-")
                        .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
                })
        );
        assert_eq!(
            environment::directory().unwrap(),
            root.join("data/wyss-console/arsenal")
        );
        let mut places = Places::from_env().unwrap();
        assert_eq!(places.home, root.join("home"));
        assert_eq!(places.folder, root.join("config/wyss-console/launch"));
        std::fs::create_dir_all(&places.home).unwrap();
        places.os_release = root.join("os-release");
        let codex_home = root.join("codex");
        std::fs::create_dir_all(codex_home.join("skills/demo")).unwrap();
        std::fs::write(
            codex_home.join("skills/demo/SKILL.md"),
            "---\nname: demo\ndescription: test\n---\n",
        )
        .unwrap();
        std::fs::write(codex_home.join("AGENTS.md"), "global!!").unwrap();
        std::fs::write(places.home.join("AGENTS.md"), "project!").unwrap();
        let inventory = inventory(&places.home);
        let mut codex = Draft::load(&places, None, CODEX, None, &BTreeSet::new()).unwrap();
        let guide = Guide {
            entries: vec![super::estimate_tests::entry(
                "demo",
                CODEX,
                &codex_home.join("skills/demo").to_string_lossy(),
                "mine",
            )],
            ..Guide::default()
        };
        let rows = catalog_rows(
            &guide,
            &super::estimate_tests::fixture_sources(&guide),
            &codex,
            &[],
            &inventory,
            &codex_home.join("skills"), &Default::default());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].category, "Unsorted");
        assert_eq!(rows[0].account.as_deref(), Some("demo"));
        let listing = inventory.1.account_listing_bytes["demo"].div_ceil(4);
        assert!(listing > 0);
        assert_eq!(estimate(&codex, &inventory, &[]), 4 + listing);
        codex.set_account_skill("demo", false);
        assert_eq!(estimate(&codex, &inventory, &[]), 4);
        codex.codex.instructions = false;
        codex.project = Choice::Exclude {
            role: String::new(),
        };
        assert_eq!(estimate(&codex, &inventory, &[]), 0);
        let mut estimate_draft =
            Draft::load(&places, None, CLAUDE, None, &BTreeSet::new()).unwrap();
        estimate_draft.claude.rules_off.push("off".into());
        estimate_draft
            .claude
            .account_skills_off
            .push("private".into());
        let options = Options {
            rules: vec!["on".into(), "off".into()],
            account_skills: vec!["account".into(), "private".into()],
            plugins: vec!["plugin".into()],
            sizes: [
                ("instructions".into(), 5),
                ("rule:on".into(), 1),
                ("rule:off".into(), 400),
                ("account:account".into(), 5),
                ("account:private".into(), 400),
                ("plugin:plugin".into(), 4),
            ]
            .into(),
            ..Options::default()
        };
        assert_eq!(
            estimate(
                &estimate_draft,
                &(options.clone(), CodexOptions::default()),
                &[]
            ),
            14_008
        );
        estimate_draft.claude.instructions = false;
        assert_eq!(
            estimate(
                &estimate_draft,
                &(options.clone(), CodexOptions::default()),
                &[]
            ),
            14_005
        );
        let missing = places.folder.join("missing-directory.toml");
        launch::list_for_editor(&places).unwrap();
        std::fs::write(
            &missing,
            "name = \"Missing fixture\"\ndirectory = \"~/absent\"\n[session]\nagent = \"codex\"\n",
        )
        .unwrap();
        assert_eq!(
            launch::get(&places, "missing-directory").unwrap_err(),
            "directory not found"
        );
        let editable = launch::get_for_editor(&places, "missing-directory").unwrap();
        assert_eq!(editable.name, "Missing fixture");
        assert_eq!(
            editable.directory,
            places.home.join("absent").display().to_string()
        );
        assert!(
            launch::list_for_editor(&places)
                .unwrap()
                .launches
                .contains(&editable)
        );

        let mut fixed = Draft::load(&places, None, CODEX, None, &BTreeSet::new()).unwrap();
        fixed.id = Some("codex-global".into());
        fixed.name = "Renamed away".into();
        assert_eq!(save(&places, &fixed).unwrap_err(), launch::FIXED_REFUSAL);
        assert!(!places.folder.join("renamed-away.toml").exists());

        let mut draft = Draft::load(&places, None, CODEX, None, &BTreeSet::new()).unwrap();
        assert!(draft.uses_global());
        assert!(!draft.dirty());
        assert!(!draft.can_save());
        draft.name = "Workspace fixture".into();
        assert!(draft.dirty());
        assert!(draft.can_save());
        draft.permission = Some("read_only".into());
        draft.project = project_choice(2, "Fixture only".into());
        assert!(!draft.uses_global());
        let saved = save(&places, &draft).unwrap();
        assert_eq!(launch::get(&places, &saved.id).unwrap(), saved);
        // Saved here, the file is approved: opening it with full access asks nothing.
        let text = std::fs::read_to_string(places.folder.join(format!("{}.toml", saved.id))).unwrap();
        let approvals = launch::Approvals::from_env().unwrap();
        let runs = launch::Runs { directory: &saved.directory, commands: &[], before: &[], bypass: true };
        assert!(approvals.check(&saved.id, &launch::approval_print(&text, &saved.directory), runs).is_ok());
        assert!(approvals.check(&saved.id, &launch::approval_print(&format!("{text}#"), &saved.directory), runs).is_err());
        assert!(approvals.check(&saved.id, &launch::approval_print(&text, "/"), runs).is_err(), "another folder asks");
        let listing = launch::list_for_editor(&places).unwrap();
        assert_eq!(
            groups(&listing.launches, "workspace fixture").1,
            vec![&saved]
        );
        let store = arsenal::open_read_only().unwrap();
        let read =
            Draft::load(&places, Some(&saved), CODEX, Some(&store), &BTreeSet::new()).unwrap();
        assert_eq!(read.permission, draft.permission);
        assert_eq!(read.project, draft.project);
        let selection = read.selection.as_ref().unwrap();
        let mut second =
            Draft::load(&places, Some(&saved), CODEX, Some(&store), &BTreeSet::new()).unwrap();
        second.id = None;
        second.name = "Another launch".into();
        let copy = save(&places, &second).unwrap();
        assert_eq!(launch::get(&places, &copy.id).unwrap(), copy);
        assert!(
            matches!(copy.kind, Kind::Session { preset: Some(name), .. } if name == selection.name)
        );
        assert_eq!(store.selections().unwrap(), std::slice::from_ref(selection));
        // `saved` shares its preset with `copy`: the first edit makes a copy of the preset ...
        let edit = |launch: &Launch, role: &str| {
            let store = arsenal::open_read_only().unwrap();
            let mut edited =
                Draft::load(&places, Some(launch), CODEX, Some(&store), &BTreeSet::new()).unwrap();
            edited.project = Choice::Role { role: role.into() };
            let saved = save(&places, &edited).unwrap();
            (saved, arsenal::open_read_only().unwrap().selections().unwrap())
        };
        let (own, after_shared) = edit(&saved, "first");
        assert_eq!(after_shared.len(), 2, "a shared preset is never rewritten");
        // ... and once the launch has its own, the next edit updates it where it stands.
        let own_preset = |launch: &Launch| match &launch.kind {
            Kind::Session { preset: Some(name), .. } => name.clone(),
            _ => unreachable!(),
        };
        let (again, after_own) = edit(&own, "second");
        assert_eq!(after_own.len(), 2, "a private preset is updated, not copied");
        assert_eq!(own_preset(&again), own_preset(&own));
        let variant = super::super::distros::DISTROS[0].fresh(true);
        let commands =
            launch::create_commands(&places, "Fixture commands", vec![variant.clone()]).unwrap();
        assert!(launch::can_delete_commands(&places, &commands.id));
        assert_eq!(launch::get(&places, &commands.id).unwrap(), commands);
        launch::save_variants(
            &places,
            &launch::VariantsRequest {
                id: commands.id.clone(),
                variants: vec![variant],
            },
        )
        .unwrap();
        launch::delete_commands(&places, &commands.id).unwrap();
        assert!(launch::get(&places, &commands.id).is_err());
        assert!(launch::can_delete_commands(&places, "actualizar-sistema"));
        launch::delete_commands(&places, "actualizar-sistema").unwrap();
        assert!(launch::get(&places, "actualizar-sistema").is_err());
    }
}

pub fn estimate(draft: &Draft, inventory: &Inventory, library: &[arsenal::store::Summary]) -> u64 {
    estimate_for(draft, inventory, library, project_bytes(draft), |id| {
        draft.items.iter().any(|selected| selected.capability == id)
    })
}

fn project_bytes(draft: &Draft) -> u64 {
    if draft.agent == CODEX {
        launch_home_codex::project_instruction_bytes(Path::new(&draft.directory))
    } else {
        0
    }
}

fn estimate_for(
    draft: &Draft,
    (claude, codex): &Inventory,
    library: &[arsenal::store::Summary],
    project_bytes: u64,
    active: impl Fn(&str) -> bool,
) -> u64 {
    if draft.agent == CLAUDE {
        return estimate_with(&draft.claude, claude, library, active);
    }
    let instructions = u64::from(draft.codex.instructions) * codex.instruction_bytes;
    let project = match &draft.project {
        Choice::Load => project_bytes.min(codex.project_doc_max_bytes.unwrap_or(u64::MAX)),
        Choice::Exclude { .. } => 0,
        Choice::Role { role } => role.len() as u64,
    };
    instructions.div_ceil(4)
        + project.div_ceil(4)
        + codex
            .account_listing_bytes
            .iter()
            .filter(|(name, _)| !draft.account_skill_exclusions().contains(name))
            .map(|(_, bytes)| bytes.div_ceil(4))
            .sum::<u64>()
        + library
            .iter()
            .filter(|item| item.provider == CODEX && item.kind == "skill" && active(&item.id))
            .map(listing_tokens)
            .sum::<u64>()
}

pub fn estimate_ceiling(options: &Options, library: &[arsenal::store::Summary]) -> u64 {
    estimate_with(&HomeSpec::default(), options, library, |_| true)
}

fn estimate_with(
    spec: &HomeSpec,
    options: &Options,
    library: &[arsenal::store::Summary],
    includes_skill: impl Fn(&str) -> bool,
) -> u64 {
    let sized = |prefix: &str, entries: &[String], off: &[String]| -> u64 {
        entries
            .iter()
            .filter(|name| !off.contains(name))
            .map(|name| {
                options
                    .sizes
                    .get(&format!("{prefix}:{name}"))
                    .copied()
                    .unwrap_or(0)
                    .div_ceil(4)
            })
            .sum()
    };
    let instructions = if spec.instructions {
        options
            .sizes
            .get("instructions")
            .copied()
            .unwrap_or(0)
            .div_ceil(4)
            + sized("rule", &options.rules, &spec.rules_off)
    } else {
        0
    };
    let listings = library
        .iter()
        .filter(|item| item.provider == CLAUDE)
        .filter(|item| match item.kind.as_str() {
            "agent" => spec.agents,
            "skill" => includes_skill(&item.id),
            _ => false,
        })
        .map(listing_tokens)
        .sum::<u64>();
    14_002
        + instructions
        + listings
        + sized("account", &options.account_skills, &spec.account_skills_off)
        + sized("plugin", &options.plugins, &spec.plugins_off)
}

pub fn k_tokens(tokens: u64) -> String {
    if (1..1000).contains(&tokens) {
        "<1k".into()
    } else {
        format!("{}k", tokens / 1000 + u64::from(tokens % 1000 >= 500))
    }
}

pub fn plugin_details<'a>(
    agent: &str,
    claude: &'a Options,
    codex: &'a CodexOptions,
) -> &'a [wyss_console::native::launch_home::PluginDetail] {
    if agent == CLAUDE {
        &claude.plugin_details
    } else {
        &codex.plugins
    }
}

pub fn plugins_off(draft: &Draft) -> &[String] {
    if draft.agent == CLAUDE {
        &draft.claude.plugins_off
    } else {
        &draft.codex.plugins_off
    }
}

pub fn set_plugin(draft: &mut Draft, id: &str, on: bool) {
    if draft.agent == CLAUDE {
        set_off(&mut draft.claude.plugins_off, id, on);
    } else {
        set_off(&mut draft.codex.plugins_off, id, on);
    }
}

pub fn codex_mcp_counts(spec: &CodexHomeSpec, options: &CodexOptions) -> (usize, usize) {
    (
        options
            .mcp
            .iter()
            .filter(|(name, inherited)| spec.mcp_enabled(name, **inherited))
            .count(),
        options.mcp.len(),
    )
}

pub fn mcp_counts(spec: &HomeSpec, options: &Options) -> (usize, usize) {
    (
        options
            .mcp
            .iter()
            .filter(|server| spec.mcp_enabled(server))
            .count()
            + usize::from(spec.mcp.is_none()),
        options.mcp.len() + 1,
    )
}

pub struct Skills {
    pub order: data::OrderFile,
    pub available: bool,
    rows: Vec<SkillRow>,
    library: Vec<arsenal::store::Summary>,
    reasons: BTreeMap<String, String>,
    copied: BTreeSet<String>,
    project_bytes: u64,
}

#[derive(Clone)]
pub struct SkillRow {
    pub name: String,
    pub section: &'static str,
    pub category: &'static str,
    account: Option<String>,
    stored: Option<String>,
    other_selected: Vec<String>,
    independent: bool,
    /// Installed on its own with a `SKILL.md`: a session can actually load it.
    loadable: bool,
    plugins: Vec<String>,
}

impl SkillRow {
    pub fn plugin_on(&self, draft: &Draft) -> bool {
        let off = plugins_off(draft);
        self.plugins.iter().any(|id| !off.contains(id))
    }
}

pub struct SkillCategory<'a> {
    pub packages: Vec<&'a PluginDetail>,
    pub label: &'static str,
    pub open: bool,
    pub entries: Vec<&'a SkillRow>,
}

pub struct SkillGroup<'a> {
    pub label: &'static str,
    pub open: bool,
    pub categories: Vec<SkillCategory<'a>>,
}

pub fn skill_category_rank(category: &str) -> usize {
    tree::group_rank(category).unwrap_or(usize::MAX)
}

pub fn ordered_skill_groups<T>(groups: BTreeMap<&str, T>) -> Vec<(&str, T)> {
    let mut groups = groups.into_iter().collect::<Vec<_>>();
    groups.sort_by_key(|(group, _)| skill_group_rank(group));
    groups
}

fn skill_group_rank(area: &str) -> usize {
    tree::area_rank(area).unwrap_or(usize::MAX)
}

/// The skills installed for `agent` on their own (not by a plugin or the account), by name.
pub fn installed_skills(places: &Places, agent: &str, directory: &Path) -> Result<BTreeSet<String>, String> {
    let closed = || crate::t!("Could not check what can load.").to_owned();
    let guide = agentconfig::guide::scan_process().filter(|(guide, _)| !guide.truncated).ok_or_else(closed)?;
    let sources = SkillSources::read(&guide, agent, directory, &places.home).map_err(|_| closed())?;
    Ok(guide
        .0
        .entries
        .iter()
        .filter(|entry| {
            entry.tool == agent && entry.kind == "skill" && !entry.set.starts_with("account:")
                && entry.unreadable != Some("no_skill_file")
                && matches!(sources.0.get(&entry.id), Some(None))
        })
        .map(|entry| entry.name.clone())
        .collect())
}

/// Where a plugin's package goes: its own placement, else where most of its skills are.
fn package_place(plugin: &PluginDetail, order: &data::OrderFile) -> (&'static str, &'static str) {
    let name = plugin.id.split('@').next().unwrap_or(&plugin.id);
    if order.items.contains_key(&format!("plugin/{name}")) {
        return placed_key(&format!("plugin/{name}"), order);
    }
    let mut votes = BTreeMap::<(&'static str, &'static str), usize>::new();
    for skill in &plugin.skills {
        let place = placed(skill, order);
        if place.1 != crate::t!("Unsorted") {
            *votes.entry(place).or_default() += 1;
        }
    }
    votes
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .map_or((crate::t!("Unsorted"), crate::t!("Unsorted")), |(place, _)| place)
}

/// The area and group of a skill, from where the order file placed it.
fn placed(name: &str, order: &data::OrderFile) -> (&'static str, &'static str) {
    placed_key(&format!("skill/{name}"), order)
}

fn placed_key(key: &str, order: &data::OrderFile) -> (&'static str, &'static str) {
    let spanish = crate::i18n::lang() == crate::i18n::Lang::Es;
    order
        .items
        .get(key)
        .and_then(|placement| tree::find(&placement.theme))
        .map_or((crate::t!("Unsorted"), crate::t!("Unsorted")), |(area, group)| {
            let area = &tree::TREE[area];
            if spanish { (area.es, group.es) } else { (area.en, group.en) }
        })
}

impl Skills {
    pub fn visible_rows<'a, 'b>(
        &'a self,
        draft: &'b Draft,
    ) -> impl Iterator<Item = &'a SkillRow> + use<'a, 'b> {
        self.rows
            .iter()
            .filter(move |row| row.independent || row.plugin_on(draft))
    }

    /// Loose skills and plugin packages by area and group. A package is listed whether its plugin
    /// is on or off: its switch lives there.
    pub fn groups<'a>(
        &'a self,
        _draft: &Draft,
        needle: &str,
        plugins: &'a [PluginDetail],
    ) -> Vec<SkillGroup<'a>> {
        type Entries<'a> = (Vec<&'a SkillRow>, Vec<&'a PluginDetail>);
        let mut groups = BTreeMap::<_, BTreeMap<_, Entries<'a>>>::new();
        for row in self
            .rows
            .iter()
            .filter(|row| row.independent && row.name.to_lowercase().contains(needle))
        {
            groups
                .entry(row.section)
                .or_default()
                .entry(row.category)
                .or_default()
                .0
                .push(row);
        }
        for plugin in plugins.iter().filter(|plugin| {
            plugin.id.to_lowercase().contains(needle)
                || plugin.skills.iter().any(|skill| skill.to_lowercase().contains(needle))
        }) {
            let (section, category) = package_place(plugin, &self.order);
            groups
                .entry(section)
                .or_default()
                .entry(category)
                .or_default()
                .1
                .push(plugin);
        }
        let searching = !needle.is_empty();
        ordered_skill_groups(groups)
            .into_iter()
            .map(|(label, categories)| {
                let mut categories = categories.into_iter().collect::<Vec<_>>();
                categories.sort_by_key(|(category, _)| skill_category_rank(category));
                SkillGroup {
                    label,
                    open: searching,
                    categories: categories
                        .into_iter()
                        .map(|(label, (mut entries, mut packages))| {
                            entries.sort_by_key(|row| row.name.to_lowercase());
                            packages.sort_by_key(|plugin| plugin.id.clone());
                            SkillCategory {
                                packages,
                                label,
                                open: searching,
                                entries,
                            }
                        })
                        .collect(),
                }
            })
            .collect()
    }

    pub fn load(
        draft: &Draft,
        store: Option<&std::sync::Mutex<Store>>,
        library: &[arsenal::store::Summary],
        inventory: &Inventory,
        home: &Path,
        guide: &(Guide, GuidePlaces),
        scans: &arsenal::library::InstalledScanCache,
    ) -> Self {
        let mut skills = Self::unavailable(draft, library);
        let codex_dir = CodexOwner::from_process(home).dir.join("skills");
        let account_root = codex_dir.strip_prefix(home).map_or_else(
            |_| codex_dir.clone(),
            |relative| Path::new("~").join(relative),
        );
        let Ok(sources) =
            SkillSources::read(guide, &draft.agent, Path::new(&draft.directory), home)
        else {
            return skills;
        };
        skills.available = true;
        let order = arsenal::environment::directory()
            .map(|directory| arsenal::order::read_all(&directory))
            .unwrap_or_default();
        skills.rows = catalog_rows(&guide.0, &sources, draft, library, inventory, &account_root, &order);
        skills.order = order;
        let relevant = skills
            .rows
            .iter()
            .filter_map(|row| row.stored.as_deref())
            .chain(draft.items.iter().map(|item| item.capability.as_str()))
            .collect::<BTreeSet<_>>();
        skills
            .library
            .retain(|item| item.kind != "skill" || relevant.contains(item.id.as_str()));
        skills
            .reasons
            .retain(|id, _| relevant.contains(id.as_str()));
        let plan = store.and_then(|store| {
            let installed = scans.scan(&draft.agent, Path::new(&draft.directory))?;
            arsenal::library::installed_items(
                &store.lock().unwrap(),
                &draft.agent,
                &draft.items,
                &skills.library,
                &installed,
            )
        });
        if let Some(items) = plan {
            skills.reasons.clear();
            for item in items {
                match item.state {
                    "from_arsenal" => {
                        skills.copied.insert(item.capability);
                    }
                    "prepared" | "absent" => {}
                    _ => {
                        skills.reasons.insert(item.capability, item.reason);
                    }
                }
            }
        }
        skills.project_bytes = project_bytes(draft);
        skills
    }

    pub fn unavailable(draft: &Draft, library: &[arsenal::store::Summary]) -> Self {
        Self {
            order: Default::default(),
            available: false,
            rows: Vec::new(),
            library: library.to_vec(),
            reasons: library
                .iter()
                .filter(|item| item.provider == draft.agent && item.kind == "skill")
                .map(|item| {
                    (
                        item.id.clone(),
                        crate::t!("Could not check what can load.").into(),
                    )
                })
                .collect(),
            copied: BTreeSet::new(),
            project_bytes: 0,
        }
    }

    fn active(&self, draft: &Draft, id: &str) -> bool {
        !self.reasons.contains_key(id) && draft.items.iter().any(|item| item.capability == id)
    }

    pub fn skill_on(&self, draft: &Draft, row: &SkillRow) -> Option<bool> {
        let can_use_library = row
            .stored
            .as_ref()
            .is_some_and(|id| !self.reasons.contains_key(id));
        // An installed skill always has a switch; one only a plugin brings follows its plugin.
        if !can_use_library && row.account.is_none() && !row.loadable {
            return None;
        }
        let library_on = row
            .stored
            .iter()
            .chain(&row.other_selected)
            .any(|id| self.active(draft, id));
        let account_on = row
            .account
            .as_ref()
            .is_some_and(|key| !draft.account_skill_exclusions().contains(key));
        let by_name = row.loadable && row.account.is_none() && draft.kept().contains(&row.name);
        Some(library_on || account_on || by_name)
    }

    /// Counted as on with no switch to say so: only a plugin that is on brings it. A skill with
    /// its own switch follows the switch, even when a plugin has one of the same name.
    pub fn fixed_on(&self, draft: &Draft, row: &SkillRow) -> bool {
        self.skill_on(draft, row).is_none() && row.plugin_on(draft)
    }

    pub fn set_row(&self, draft: &mut Draft, row: &SkillRow, on: bool) {
        // An explicit edit controls this name as a whole. A preset can still carry old
        // copies until its owner changes this row. Turning it back on uses the current copy.
        for id in &row.other_selected {
            draft.set_skill(id, false);
        }
        let copy = row.stored.as_ref().filter(|id| !self.reasons.contains_key(*id));
        if let Some(id) = &row.stored {
            draft.set_skill(id, on && copy.is_some());
        }
        if row.loadable && row.account.is_none() {
            // The name is only needed when no copy stands for the skill.
            draft.keep_skill(&row.name, on && copy.is_none());
        }
        if let Some(key) = &row.account {
            draft.set_account_skill(key, on);
        }
    }

    pub fn skill_hint(&self, row: &SkillRow) -> &str {
        match &row.stored {
            Some(id) => self.reasons.get(id).map_or_else(
                || {
                    if self.copied.contains(id) {
                        crate::t!("Copied to the session from Arsenal")
                    } else {
                        ""
                    }
                },
                String::as_str,
            ),
            None if row.account.is_none() && !row.loadable => crate::t!("Read only"),
            None => "",
        }
    }

    pub fn row_active(&self, draft: &Draft, row: &SkillRow) -> bool {
        row.plugin_on(draft) || self.skill_on(draft, row) == Some(true)
    }

    pub fn counts(&self, draft: &Draft) -> (usize, usize) {
        self.rows.iter().fold((0, 0), |(on, total), row| {
            (on + usize::from(self.row_active(draft, row)), total + 1)
        })
    }

    pub fn estimate(&self, draft: &Draft, inventory: &Inventory) -> u64 {
        estimate_for(draft, inventory, &self.library, self.project_bytes, |id| {
            self.active(draft, id)
        })
    }

    pub fn estimate_ceiling(&self, draft: &Draft, inventory: &Inventory) -> u64 {
        if draft.agent == CLAUDE {
            return estimate_ceiling(&inventory.0, &self.library);
        }
        let mut all = draft.clone();
        all.codex = CodexHomeSpec::default();
        estimate_for(&all, inventory, &self.library, self.project_bytes, |_| true).max(1)
    }

    pub fn listings(&self, draft: &Draft) -> u64 {
        self.visible_rows(draft)
            .filter_map(|row| row.stored.as_deref())
            .filter(|id| self.active(draft, id))
            .filter_map(|id| self.library.iter().find(|item| item.id == id))
            .map(listing_tokens)
            .sum()
    }
}

fn listing_tokens(item: &arsenal::store::Summary) -> u64 {
    (item.name.len() as u64 + item.description.len() as u64 + 24).div_ceil(4)
}

fn catalog_rows(
    guide: &Guide,
    sources: &SkillSources,
    draft: &Draft,
    library: &[arsenal::store::Summary],
    (claude, codex): &Inventory,
    codex_account_root: &Path,
    order: &data::OrderFile,
) -> Vec<SkillRow> {
    // The guide is the skill source for Personalización → Arsenal. Its other inputs
    // add hooks, MCP, display order and on/off badges without changing skill membership.
    let inventory = agentconfig::Inventory {
        sources: Vec::new(),
        items: Vec::new(),
        truncated: false,
    };
    let catalog = data::build(
        guide,
        &inventory,
        &guide.sets,
        &BTreeMap::new(),
        &data::OrderFile::default(),
        "en",
    );
    let mut locations = BTreeMap::<_, Vec<_>>::new();
    for entry in guide.entries.iter().filter(|entry| {
        entry.tool == draft.agent && entry.kind == "skill" && sources.0.contains_key(&entry.id)
    }) {
        locations
            .entry(entry.name.as_str())
            .or_default()
            .push(entry);
    }
    let mut stored_by_name = BTreeMap::<_, Vec<_>>::new();
    for item in library
        .iter()
        .filter(|item| item.provider == draft.agent && item.kind == "skill")
    {
        stored_by_name
            .entry(item.name.as_str())
            .or_default()
            .push(item);
    }
    catalog
        .items
        .into_iter()
        .filter_map(|item| {
            if item.kind != "skill" || !item.tools.contains(&draft.agent) {
                return None;
            }
            let entries = locations.get(item.name.as_str())?;
            let independent = entries
                .iter()
                .filter(|entry| matches!(sources.0.get(&entry.id), Some(None)));
            let plugins = entries
                .iter()
                .filter_map(|entry| sources.0.get(&entry.id)?.clone())
                .collect();
            let account = independent.clone().find_map(|entry| {
                if entry.set == "account:claude_code" {
                    let key = format!(
                        "{}{}",
                        wyss_console::native::launch_home::ACCOUNT_PREFIX,
                        item.name
                    );
                    claude.account_skills.contains(&key).then_some(key)
                } else if draft.agent == CODEX {
                    let key = Path::new(&entry.origin)
                        .strip_prefix(codex_account_root)
                        .ok()?
                        .to_str()?;
                    codex
                        .account_skills
                        .iter()
                        .find(|name| name.as_str() == key)
                        .cloned()
                } else {
                    None
                }
            });
            let entries_in_library = stored_by_name.get(item.name.as_str()).into_iter().flatten();
            let is_selected = |id: &str| draft.items.iter().any(|item| item.capability == id);
            let mut matches = entries_in_library.clone().filter(|stored| {
                independent.clone().any(|entry| {
                    stored.origin == entry.origin && entry.unreadable != Some("no_skill_file")
                })
            });
            // Prefer a matching selection (including its pin). For an account skill without a
            // selected library copy, its existing account control is enough to change the launch.
            let stored = matches
                .clone()
                .find(|item| is_selected(&item.id))
                .or_else(|| {
                    if account.is_none() {
                        matches.next()
                    } else {
                        None
                    }
                })
                .map(|item| item.id.clone());
            let other_selected = entries_in_library
                .filter(|item| stored.as_ref() != Some(&item.id) && is_selected(&item.id))
                .map(|item| item.id.clone())
                .collect();
            let (section, category) = placed(&item.name, order);
            Some(SkillRow {
                name: item.name,
                section,
                category,
                account,
                stored,
                other_selected,
                loadable: independent.clone().any(|entry| entry.unreadable != Some("no_skill_file")),
                independent: independent.count() != 0,
                plugins,
            })
        })
        .collect()
}

pub fn hook_tab_counts(draft: &Draft, options: &Options, codex: &CodexOptions) -> (usize, usize) {
    let (entries, fixed) = if draft.agent == CLAUDE {
        (&options.hooks, 0)
    } else {
        (
            &codex.hooks,
            hooks(&fixed_hooks(codex))
                .iter()
                .map(|(_, rows)| rows.len())
                .sum(),
        )
    };
    let (on, total) = hook_counts(draft, &hooks(entries));
    (on + fixed, total + fixed)
}

#[cfg(test)]
mod estimate_tests {
    use super::*;

    pub(super) fn fixture_sources(guide: &Guide) -> SkillSources {
        SkillSources(
            guide
                .entries
                .iter()
                .map(|entry| (entry.id.clone(), None))
                .collect(),
        )
    }

    #[test]
    fn skill_groups_follow_the_tree_and_open_only_while_searching() {
        let mut agent = entry("graphify", CLAUDE, "~/.claude/agents/graphify.md", "agents");
        agent.kind = "agent";
        let guide = Guide {
            entries: vec![
                entry(
                    "frontend-design",
                    CLAUDE,
                    "~/.claude/skills/frontend-design",
                    "mine",
                ),
                entry(
                    "investigate",
                    CLAUDE,
                    "~/.claude/skills/investigate",
                    "mine",
                ),
                entry(
                    "firecrawl-scrape",
                    CLAUDE,
                    "~/.claude/skills/firecrawl-scrape",
                    "mine",
                ),
                entry("typescript", CODEX, "~/.agents/skills/typescript", "mine"),
                agent,
            ],
            ..Guide::default()
        };
        let draft = Draft::basic(&places(), None, CLAUDE);
        let mut skills = Skills::unavailable(&draft, &[]);
        let placement = |group: &str| data::Placement { theme: group.into(), task: group.into(), summary: "x".into() };
        let placements = data::OrderFile {
            version: 1,
            items: BTreeMap::from([
                ("skill/investigate".into(), placement("debugging")),
                ("skill/firecrawl-scrape".into(), placement("research")),
            ]),
        };
        skills.rows = catalog_rows(
            &guide,
            &fixture_sources(&guide),
            &draft,
            &[],
            &Inventory::default(),
            Path::new("~/.codex/skills"), &placements);
        let names = |needle: &str| {
            skills
                .groups(&draft, needle, &[])
                .iter()
                .map(|group| {
                    let categories: Vec<_> = group.categories.iter().map(|category| (category.label, category.open)).collect();
                    (group.label, group.open, categories)
                })
                .collect::<Vec<_>>()
        };
        let all = names("");
        let labels: Vec<_> = all.iter().map(|group| group.0).collect();
        assert!(labels.iter().position(|label| *label == "Quality") < labels.iter().position(|label| *label == "Knowledge and content"));
        assert!(all.iter().all(|group| !group.1 && group.2.iter().all(|category| !category.1)));
        assert_eq!(names("investigate"), [("Quality", true, vec![("Debugging", true)])]);
    }

    #[test]
    fn workspace_uses_provider_switches_in_an_isolated_account() {
        crate::personalization_round_trip(
            "workspace-skill-switches",
            "workspace::model::estimate_tests::skill_switches_child",
        );
    }

    #[test]
    fn skill_switches_child() {
        use nix::port::fs::symlink;
        use std::fs;
        let Some(root) = crate::personalization_child_root("workspace-skill-switches") else {
            return;
        };
        let places = Places::from_env().unwrap();
        assert_eq!(places.home, root.join("home"));
        let claude = places.home.join(".claude");
        let codex = root.join("codex");
        let project = places.home.join("project");
        fs::create_dir_all(project.join(".claude")).unwrap();
        let skill = |path: &Path| {
            fs::create_dir_all(path).unwrap();
            fs::write(
                path.join("SKILL.md"),
                "---\ndescription: Fixture skill\n---\n",
            )
            .unwrap();
        };
        let installed = |market: &str, unique: &str| {
            let root = claude.join(format!("plugins/cache/{market}/package/1"));
            fs::create_dir_all(root.join(".claude-plugin")).unwrap();
            fs::write(
                root.join(".claude-plugin/plugin.json"),
                r#"{"name":"package"}"#,
            )
            .unwrap();
            skill(&root.join("skills/shared"));
            skill(&root.join("skills").join(unique));
            root
        };
        let disabled = installed("one", "plugin-off");
        let enabled = installed("two", "plugin-on");
        fs::write(
            claude.join("plugins/installed_plugins.json"),
            serde_json::to_vec(&serde_json::json!({"plugins":{
                "package@one":[{"installPath": disabled}],
                "package@two":[{"installPath": enabled}],
            }}))
            .unwrap(),
        )
        .unwrap();
        skill(&claude.join("skills/provider-off"));
        skill(&claude.join("skills/project-off"));
        skill(&claude.join("skills/synced/acct/account"));
        symlink(
            disabled.join("skills/shared"),
            claude.join("skills/own-link"),
        )
        .unwrap();
        fs::write(
            claude.join("settings.json"),
            r#"{"skillOverrides":{"provider-off":"off"},"enabledPlugins":{"package@one":false,"package@two":true}}"#,
        ).unwrap();
        fs::write(
            project.join(".claude/settings.local.json"),
            r#"{"skillOverrides":{"project-off":"off"}}"#,
        )
        .unwrap();

        skill(&codex.join("skills/twin"));
        skill(&places.home.join(".agents/skills/twin"));
        skill(&codex.join("skills/codex-off"));
        skill(&codex.join("skills/.system/fixture-bundled"));
        skill(&codex.join("plugins/cache/market/tool/1/skills/codex-plugin-off"));
        let disable = |path: &Path| {
            format!(
                "[[skills.config]]\npath = {}\nenabled = false\n",
                serde_json::to_string(path).unwrap()
            )
        };
        let codex_config = format!(
            "[skills.bundled]\nenabled = false\n[plugins.\"tool@market\"]\nenabled = false\n{}{}",
            disable(&codex.join("skills/twin/SKILL.md")),
            disable(&codex.join("skills/codex-off/SKILL.md")),
        );
        fs::write(codex.join("config.toml"), &codex_config).unwrap();
        let guide = agentconfig::guide::scan_process().unwrap();
        assert!(!guide.0.truncated);
        let inventory = inventory(&places.home);
        let scans = arsenal::library::InstalledScanCache::default();
        let load = |draft: &Draft| {
            Skills::load(draft, None, &[], &inventory, &places.home, &guide, &scans)
        };
        let names = |skills: &Skills, draft: &Draft| {
            skills
                .visible_rows(draft)
                .map(|row| row.name.clone())
                .collect::<Vec<_>>()
        };
        let mut draft = Draft::basic(&places, None, CLAUDE);
        draft.directory = project.to_string_lossy().into_owned();
        draft.items.push(Item {
            capability: "pinned-fixture".into(),
            revision: Some(3),
        });
        let skills = load(&draft);
        assert!(skills.available);
        assert_eq!(
            names(&skills, &draft),
            ["account", "own-link", "plugin-on", "shared"]
        );
        assert_eq!(skills.counts(&draft), (3, 4));
        // A loose skill named like one of a plugin that is on: its own switch decides, not the plugin.
        let mut twin = skills.rows.iter().find(|row| row.name == "own-link").unwrap().clone();
        twin.plugins = vec!["package@two".into()];
        assert!(twin.plugin_on(&draft));
        assert!(!skills.fixed_on(&draft, &twin));
        (twin.loadable, twin.stored) = (false, None);
        assert!(skills.fixed_on(&draft, &twin), "nothing but the plugin brings it");
        // Without a selection every installed skill loads, so saving one must keep them all by name.
        let global = Draft::load(&places, None, CLAUDE, None, &BTreeSet::new()).unwrap();
        assert!(global.kept().contains(&"own-link".to_owned()), "{:?}", global.kept());
        assert!(!global.kept().contains(&"plugin-on".to_owned()));

        set_plugin(&mut draft, "package@two", false);
        assert_eq!(names(&skills, &draft), ["account", "own-link"]);
        // The package row stays when off: it holds the switch that turns it back on.
        let plugins = [PluginDetail { id: "package@two".into(), skills: vec!["plugin-on".into()], ..Default::default() }];
        let listed: Vec<_> = skills
            .groups(&draft, "", &plugins)
            .iter()
            .flat_map(|group| &group.categories)
            .flat_map(|category| &category.packages)
            .map(|plugin| plugin.id.clone())
            .collect();
        assert_eq!(listed, ["package@two"]);
        assert_eq!(skills.counts(&draft), (1, 4));
        draft.set_account_skill("anthropic-skills:account", false);
        assert_eq!(names(&skills, &draft), ["account", "own-link"]);
        assert_eq!(skills.counts(&draft), (0, 4));
        set_plugin(&mut draft, "package@two", true);
        assert_eq!(skills.counts(&draft), (2, 4));
        assert_eq!(
            draft.items,
            [Item {
                capability: "pinned-fixture".into(),
                revision: Some(3)
            }]
        );

        let draft = Draft::basic(&places, None, CODEX);
        let skills = load(&draft);
        assert!(skills.available);
        assert_eq!(names(&skills, &draft), ["twin"]);
        assert_eq!(skills.counts(&draft), (0, 1));
        fs::write(
            codex.join("config.toml"),
            format!(
                "{codex_config}{}",
                disable(&places.home.join(".agents/skills/twin/SKILL.md")),
            ),
        )
        .unwrap();
        assert!(names(&load(&draft), &draft).is_empty());
        let mut draft = draft;
        let nested = project.join("nested");
        fs::create_dir_all(project.join(".git")).unwrap();
        fs::create_dir_all(project.join(".codex")).unwrap();
        fs::create_dir_all(nested.join(".codex")).unwrap();
        let project_path = serde_json::to_string(&project).unwrap();
        let trusted =
            format!("{codex_config}\n[projects.{project_path}]\ntrust_level = \"trusted\"\n");
        fs::write(codex.join("config.toml"), &trusted).unwrap();
        let both_twins_off = format!(
            "{}{}",
            disable(&codex.join("skills/twin/SKILL.md")),
            disable(&places.home.join(".agents/skills/twin/SKILL.md")),
        );
        let owner_off = disable(&codex.join("skills/codex-off/SKILL.md"));
        fs::write(
            project.join(".codex/config.toml"),
            format!("[skills.bundled]\nenabled = true\n[plugins.\"tool@market\"]\nenabled = true\n{both_twins_off}{owner_off}",),
        )
        .unwrap();
        draft.directory = project.to_string_lossy().into_owned();
        assert_eq!(
            names(&load(&draft), &draft),
            ["codex-plugin-off", "fixture-bundled"]
        );
        fs::write(
            nested.join(".codex/config.toml"),
            format!(
                "[skills.bundled]\nenabled = false\n[plugins.\"tool@market\"]\nenabled = false\n{owner_off}{}",
                disable(&places.home.join(".agents/skills/twin/SKILL.md")),
            ),
        )
        .unwrap();
        draft.directory = nested.to_string_lossy().into_owned();
        assert_eq!(names(&load(&draft), &draft), ["twin"]);

        fs::write(nested.join(".codex/config.toml"), "[").unwrap();
        assert!(!load(&draft).available);
        fs::write(codex.join("config.toml"), &codex_config).unwrap();
        assert_eq!(
            names(&load(&draft), &draft),
            ["twin"],
            "untrusted project settings are skipped"
        );

        let link = places.home.join("project-link");
        symlink(&project, &link).unwrap();
        draft.directory = link.to_string_lossy().into_owned();
        assert!(
            !load(&draft).available,
            "an unverifiable launch path cannot use the account-only state"
        );
        draft.directory = places.home.to_string_lossy().into_owned();
        fs::write(codex.join("config.toml"), "[").unwrap();
        assert!(!load(&draft).available);
        assert!(draft.items.is_empty());
    }

    #[test]
    fn a_skill_by_name_is_off_only_when_both_the_name_and_its_copy_are_gone() {
        let mut draft = Draft::basic(&places(), None, CLAUDE);
        let copies = BTreeSet::from(["copy".to_owned()]);
        draft.set_named("own", &copies, true);
        assert_eq!(draft.kept(), ["own"]);
        draft.set_skill("copy", true);
        draft.set_named("own", &copies, false);
        assert!(draft.kept().is_empty() && draft.items.is_empty());
        draft.set_skill("copy", true);
        draft.set_named("own", &copies, true);
        assert!(draft.kept().is_empty(), "its copy already stands for it");
    }

    fn places() -> Places {
        Places {
            home: "/fixture-home".into(),
            folder: "/fixture-home/config/launch".into(),
            os_release: "/fixture-os-release".into(),
        }
    }

    pub(super) fn entry(
        name: &str,
        provider: &'static str,
        origin: &str,
        set: &str,
    ) -> agentconfig::guide::GuideEntry {
        agentconfig::guide::GuideEntry {
            id: format!("{provider}/skill/{set}/{name}"),
            tool: provider,
            kind: "skill",
            name: name.into(),
            description: "Fixture description".into(),
            argument_hint: None,
            set: set.into(),
            origin: origin.into(),
            linked_to: None,
            scope: None,
            codex_differs: false,
            unreadable: None,
            description_cut: false,
            description_es: None,
        }
    }

    #[test]
    fn current_catalog_deduplicates_accounts_and_ignores_historical_skills() {
        use arsenal::store::{NewCapability, identity};
        let mut store = Store::open(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let mut import = |name: &str, source: &str, origin: &str| {
            store
                .import(&NewCapability {
                    identity: identity(CODEX, "skill", source, name),
                    provider: CODEX.into(),
                    source: source.into(),
                    kind: "skill".into(),
                    name: name.into(),
                    description: String::new(),
                    origin: origin.into(),
                    files: vec![("SKILL.md".into(), b"Fixture skill".to_vec())],
                })
                .unwrap()
                .capability
        };
        let current = import("shared", "codex_home_skills", "~/.codex/skills/shared");
        let stale = import("shared", "codex_user_skills", "~/.agents/skills/shared");
        let gone = import("gone", "codex_user_skills", "~/.agents/skills/gone");
        let missing_file = import("empty", "codex_user_skills", "~/.agents/skills/empty");
        let mut empty = entry("empty", CODEX, "~/.agents/skills/empty", "mine");
        empty.unreadable = Some("no_skill_file");
        let guide = Guide {
            entries: vec![
                entry("shared", CODEX, "~/.codex/skills/shared", "mine"),
                entry(
                    "shared",
                    CODEX,
                    "~/.codex/plugins/cache/fixture/skills/shared",
                    "plugin:codex:fixture",
                ),
                entry("fresh", CODEX, "~/.agents/skills/fresh", "mine"),
                empty,
                entry("other-tool", CLAUDE, "~/.claude/skills/other-tool", "mine"),
            ],
            ..Guide::default()
        };
        let library = store.list().unwrap();
        let live = live_skill_ids(&guide, &fixture_sources(&guide), &library);
        assert_eq!(live, BTreeSet::from([current.clone()]));
        let mut draft = Draft::basic(&places(), None, CLAUDE);
        change_agent(&mut draft, Some(&store), CODEX, &live, BTreeSet::from(["fresh".to_owned()])).unwrap();
        assert_eq!(draft.kept(), ["fresh"], "switching agent keeps what that agent has installed");
        assert_eq!(
            draft.items,
            [Item {
                capability: current.clone(),
                revision: None
            }]
        );

        let mut preset = Draft::basic(&places(), None, CODEX);
        let pin = |capability| Item {
            capability,
            revision: Some(1),
        };
        preset.items = vec![
            pin(current.clone()),
            pin(stale.clone()),
            pin(gone),
            pin(missing_file),
        ];
        preset.selection = Some(Selection {
            id: "fixture".into(),
            name: "Fixture".into(),
            provider: CODEX.into(),
            items: preset.items.clone(),
            composites: Vec::new(),
            created_at: 0,
            updated_at: 0,
        });
        let inventory = (
            Options::default(),
            CodexOptions {
                account_skills: vec!["shared".into()],
                ..CodexOptions::default()
            },
        );
        let mut skills = Skills::unavailable(&preset, &library);
        skills.reasons.clear();
        skills.rows = catalog_rows(
            &guide,
            &fixture_sources(&guide),
            &preset,
            &library,
            &inventory,
            Path::new("~/.codex/skills"), &Default::default());
        assert_eq!(
            skills
                .rows
                .iter()
                .map(|row| row.name.as_str())
                .collect::<Vec<_>>(),
            ["empty", "fresh", "shared"]
        );
        // A folder without SKILL.md loads nothing; an installed skill without a copy has a switch.
        assert_eq!(skills.skill_on(&preset, &skills.rows[0]), None);
        assert_eq!(skills.skill_hint(&skills.rows[0]), "Read only");
        let fresh = &skills.rows[1];
        assert_eq!(skills.skill_on(&preset, fresh), Some(false));
        skills.set_row(&mut preset, fresh, true);
        assert_eq!(preset.kept(), ["fresh"]);
        assert_eq!(skills.skill_on(&preset, fresh), Some(true));
        skills.set_row(&mut preset, fresh, false);
        assert!(preset.kept().is_empty());
        let shared = &skills.rows[2];
        assert_eq!(shared.account.as_deref(), Some("shared"));
        assert_eq!(shared.stored.as_deref(), Some(current.as_str()));
        let saved = preset.selection.as_ref().unwrap().items.clone();
        assert_eq!(preset.items, saved);
        assert_eq!(skills.counts(&preset), (1, 3));
        skills.set_row(&mut preset, shared, false);
        assert_eq!(skills.counts(&preset), (0, 3));
        assert_eq!(preset.account_skill_exclusions(), ["shared"]);
        assert!(
            preset
                .items
                .iter()
                .all(|item| item.capability != current && item.capability != stale)
        );
        skills.set_row(&mut preset, shared, true);
        assert_eq!(skills.counts(&preset), (1, 3));
        assert!(preset.account_skill_exclusions().is_empty());
        assert_eq!(preset.items.len(), saved.len() - 1);
        assert!(
            saved
                .iter()
                .filter(|item| item.capability != stale)
                .all(|item| preset.items.contains(item))
        );
        assert_eq!(preset.selection.as_ref().unwrap().items, saved);
        assert_eq!(store.list().unwrap(), library);

        skills
            .reasons
            .insert(current.clone(), "Missing revision".into());
        let shared = &skills.rows[2];
        assert_eq!(skills.skill_on(&preset, shared), Some(true));
        skills.set_row(&mut preset, shared, false);
        assert_eq!(skills.skill_on(&preset, shared), Some(false));
        skills.set_row(&mut preset, shared, true);
        assert_eq!(skills.skill_on(&preset, shared), Some(true));
        assert!(!preset.items.iter().any(|item| item.capability == current));
    }

    #[test]
    fn claude_account_row_uses_provider_override_key() {
        let guide = Guide {
            entries: vec![
                entry(
                    "fixture",
                    CLAUDE,
                    "~/.claude/skills/synced/account/fixture",
                    "account:claude_code",
                ),
                entry("fixture", CODEX, "~/.agents/skills/fixture", "mine"),
            ],
            ..Guide::default()
        };
        let mut draft = Draft::basic(&places(), None, CLAUDE);
        let inventory = (
            Options {
                account_skills: vec!["anthropic-skills:fixture".into()],
                ..Options::default()
            },
            CodexOptions::default(),
        );
        let mut skills = Skills::unavailable(&draft, &[]);
        skills.rows = catalog_rows(
            &guide,
            &fixture_sources(&guide),
            &draft,
            &[],
            &inventory,
            Path::new("~/.codex/skills"), &Default::default());
        assert_eq!(skills.rows.len(), 1);
        let row = &skills.rows[0];
        assert_eq!(row.name, "fixture");
        assert_eq!(row.category, "Unsorted");
        assert_eq!(skills.skill_on(&draft, row), Some(true));
        skills.set_row(&mut draft, row, false);
        assert_eq!(
            draft.account_skill_exclusions(),
            ["anthropic-skills:fixture"]
        );
        assert_eq!(skills.skill_on(&draft, row), Some(false));
    }

    #[test]
    fn formats_tokens_like_workspace() {
        assert_eq!(k_tokens(0), "0k");
        assert_eq!(k_tokens(999), "<1k");
        assert_eq!(k_tokens(34_500), "35k");
    }
}

#[cfg(test)]
#[test]
fn codex_workspace_offers_mcp_and_edits() {
    assert!(tabs(CODEX).any(|(id, _)| id == "mcp"));
    assert!(permissions(CODEX).any(|id| id == "edits"));
}
