//! Data contract for the Arsenal screen. This module has no GTK dependency.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::tree;
use crate::agentconfig::{
    Inventory,
    guide::{Guide, GuideEntry, GuideSet},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    pub key: String,
    pub kind: String,
    pub name: String,
    pub description: String,
    pub origins: BTreeSet<String>,
    pub summary: Option<String>,
    pub tools: BTreeSet<String>,
    pub off: BTreeSet<String>,
    pub package: Option<String>,
    pub uses: Vec<String>,
    /// The names under which Claude Code records its use; none for what only Codex has.
    pub recorded: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Band {
    pub task: Option<String>,
    pub items: Vec<usize>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Theme {
    pub name: String,
    pub bands: Vec<Band>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Arsenal {
    pub items: Vec<Item>,
    pub themes: Vec<Theme>,
}

fn package_for(
    entry: &GuideEntry,
    sets: &[GuideSet],
    own_counts: &BTreeMap<String, usize>,
) -> Option<String> {
    if let Some(set) = sets.iter().find(|set| {
        set.key == entry.set && !matches!(set.kind, "repos" | "account" | "system")
    }) {
        return Some(set.name.clone());
    }
    let prefix = entry.name.split_once('-')?.0.to_owned();
    (own_counts.get(&prefix).copied().unwrap_or_default() >= 3).then_some(prefix)
}

/// Claude Code writes the skills of a plugin as `plugin:skill`, and the account's with its own prefix.
fn recorded_name(entry: &GuideEntry, sets: &[GuideSet]) -> String {
    match sets.iter().find(|set| set.key == entry.set) {
        Some(set) if set.kind == "plugin" => format!("{}:{}", set.name, entry.name),
        Some(set) if set.kind == "account" => format!("{}{}", crate::native::launch_home::ACCOUNT_PREFIX, entry.name),
        _ => entry.name.clone(),
    }
}

fn source_origin(source: crate::agentconfig::SourceKey) -> &'static str {
    use crate::agentconfig::SourceKey::*;
    match source {
        ClaudeManagedSettings if cfg!(windows) => r"C:\Program Files\ClaudeCode\managed-settings.json",
        ClaudeManagedSettings => "/etc/claude-code/managed-settings.json",
        ClaudeUserSettings => "$CLAUDE_CONFIG_DIR/settings.json or ~/.claude/settings.json",
        ClaudeUserState => "$CLAUDE_CONFIG_DIR/.claude.json or ~/.claude.json",
        ClaudeUserSkills => "~/.claude/skills",
        ClaudeUserRules => "~/.claude/rules",
        ClaudeProjectSettings => ".claude/settings.json",
        ClaudeProjectLocalSettings => ".claude/settings.local.json",
        ClaudeProjectMcp => ".mcp.json",
        ClaudeProjectSkills => ".claude/skills",
        ClaudeProjectRules => ".claude/rules",
        CodexSystemRequirements if cfg!(windows) => r"%ProgramData%\OpenAI\Codex\requirements.toml",
        CodexSystemRequirements => "/etc/codex/requirements.toml",
        CodexSystemManaged if cfg!(windows) => r"%ProgramData%\OpenAI\Codex\managed_config.toml",
        CodexSystemManaged => "/etc/codex/managed_config.toml",
        CodexUserConfig => "$CODEX_HOME/config.toml or ~/.codex/config.toml",
        CodexUserHooks => "$CODEX_HOME/hooks.json or ~/.codex/hooks.json",
        CodexUserRules => "~/.codex/rules",
        CodexUserSkills => "~/.agents/skills",
        CodexProjectConfig => ".codex/config.toml",
        CodexProjectRules => ".codex/rules",
        OpencodeUserConfig => "~/.config/opencode/opencode.jsonc or opencode.json",
        OpencodeUserRules => "~/.config/opencode/AGENTS.md",
        OpencodeProjectConfig => "opencode.jsonc or opencode.json",
        OpencodeProjectRules => "AGENTS.md",
    }
}

pub fn build(
    guide: &Guide,
    inventory: &Inventory,
    sets: &[GuideSet],
    off: &BTreeMap<String, BTreeSet<String>>,
    order: &OrderFile,
    language: &str,
) -> Arsenal {
    let mut items: BTreeMap<String, Item> = BTreeMap::new();
    let mut own_counts = BTreeMap::new();
    for entry in &guide.entries {
        if (entry.set == "mine" || (entry.kind == "agent" && entry.set == "agents"))
            && let Some(prefix) = entry.name.split_once('-').map(|x| x.0)
        {
            *own_counts.entry(prefix.to_owned()).or_insert(0) += 1;
        }
    }
    for entry in &guide.entries {
        let key = format!("{}/{}", entry.kind, entry.name);
        let item = items.entry(key.clone()).or_insert_with(|| Item {
            key,
            kind: entry.kind.to_owned(),
            name: entry.name.clone(),
            description: if language == "es" {
                entry.description_es.clone().unwrap_or_else(|| entry.description.clone())
            } else {
                entry.description.clone()
            },
            origins: BTreeSet::from([entry.origin.clone()]),
            summary: None,
            tools: BTreeSet::new(),
            off: BTreeSet::new(),
            package: package_for(entry, sets, &own_counts),
            uses: Vec::new(),
            recorded: BTreeSet::new(),
        });
        item.tools.insert(entry.tool.to_owned());
        if entry.kind == "skill" && entry.tool == "claude_code" {
            item.recorded.insert(recorded_name(entry, sets));
        }
        if off
            .get(entry.tool)
            .is_some_and(|names| names.contains(&entry.name))
        {
            item.off.insert(entry.tool.to_owned());
        }
        if entry.kind == "skill"
            && item.package.is_none()
            && let Some(hint) = &entry.argument_hint
        {
            let uses = hint_uses(hint);
            if uses.len() >= 4 {
                item.uses = uses;
                item.package = Some(entry.name.clone());
            }
        }
    }
    for raw in &inventory.items {
        let kind = match raw.kind {
            crate::agentconfig::ItemKind::Hook => "hook",
            crate::agentconfig::ItemKind::McpServer => "mcp",
            _ => continue,
        };
        let tool = match raw.provider {
            crate::agentconfig::ProviderId::ClaudeCode => "claude_code",
            crate::agentconfig::ProviderId::Codex => "codex",
            crate::agentconfig::ProviderId::Opencode => "opencode",
        }
        .to_owned();
        let mut name = raw.name.as_str().to_owned();
        let mut description = if kind == "mcp" { "MCP server".to_owned() } else { String::new() };
        if kind == "hook" {
            let details = serde_json::to_value(&raw.detail).unwrap_or_default();
            let fields = details["value"].as_array();
            let field = |wanted: &str| {
                fields
                    .and_then(|fields| fields.iter().find(|entry| entry[0].as_str() == Some(wanted)))
                    .and_then(|entry| entry[1]["value"]["text"].as_str())
                    .unwrap_or_default()
            };
            let event = name.split(" · ").next().unwrap_or(&name).to_owned();
            name = hook_script_name(field("command")).unwrap_or(&name).to_owned();
            description = event;
        }
        let key = format!("{kind}/{name}");
        let item = items.entry(key.clone()).or_insert_with(|| Item {
            key,
            kind: kind.to_owned(),
            name,
            description,
            origins: BTreeSet::from([source_origin(raw.source).to_owned()]),
            summary: None,
            tools: BTreeSet::new(),
            off: BTreeSet::new(),
            package: None,
            uses: Vec::new(),
            recorded: BTreeSet::new(),
        });
        item.tools.insert(tool);
        item.origins.insert(source_origin(raw.source).to_owned());
    }
    let mut result = Arsenal {
        items: items.into_values().collect(),
        themes: Vec::new(),
    };
    let mut buckets: BTreeMap<String, BTreeMap<Option<String>, Vec<usize>>> = BTreeMap::new();
    for (index, item) in result.items.iter_mut().enumerate() {
        if let Some(placed) = order
            .items
            .get(&item.key)
            .filter(|placed| valid_placement(placed))
        {
            item.summary = Some(placed.summary.clone());
        }
        if let Some(placed) = order.items.get(&item.key).filter(|placed| {
            valid_placement(placed) && tree::rank(&placed.theme).is_some()
        }) {
            buckets
                .entry(placed.theme.clone())
                .or_default()
                .entry(Some(placed.task.clone()))
                .or_default()
                .push(index);
        } else {
            buckets
                .entry(tree::UNSORTED.into())
                .or_default()
                .entry(None)
                .or_default()
                .push(index);
        }
    }
    result.themes = buckets
        .into_iter()
        .map(|(name, bands)| Theme {
            name,
            bands: bands
                .into_iter()
                .map(|(task, items)| Band { task, items })
                .collect(),
        })
        .collect();
    result.themes.sort_by_key(|theme| tree::rank(&theme.name).unwrap_or(usize::MAX));
    result
}

fn valid_placement(placement: &Placement) -> bool {
    [&placement.theme, &placement.task, &placement.summary]
        .iter()
        .zip([20, 24, 160])
        .all(|(text, limit)| {
            !text.trim().is_empty()
                && text.chars().count() <= limit
                && !text.chars().any(char::is_control)
        })
}

fn hook_script_name(command: &str) -> Option<&str> {
    let words = || command.split_whitespace().map(|word| word.trim_matches(['\'', '"']));
    words()
        .find(|word| [".py", ".sh", ".js", ".mjs", ".ts", ".rb"].iter().any(|ext| word.ends_with(ext)))
        .or_else(|| {
            words().find(|word| {
                !word.is_empty()
                    && !word.starts_with("/usr/bin/")
                    && !matches!(*word, "bash" | "sh" | "python" | "python3" | "node")
            })
        })
        .and_then(|word| word.rsplit(std::path::is_separator).next())
}

fn hint_uses(text: &str) -> Vec<String> {
    let Some(start) = text.find('[') else {
        return Vec::new();
    };
    let Some(end) = text[start + 1..].find(']') else {
        return Vec::new();
    };
    text[start + 1..start + 1 + end]
        .split(['|', '·'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderFile {
    pub version: u32,
    pub items: BTreeMap<String, Placement>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub theme: String,
    pub task: String,
    pub summary: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(name: &str, set: &str, argument_hint: Option<&str>) -> GuideEntry {
        GuideEntry {
            id: format!("claude_code/skill/{set}/{name}"),
            tool: "claude_code",
            kind: "skill",
            name: name.into(),
            description: "desc".into(),
            argument_hint: argument_hint.map(str::to_owned),
            set: set.into(),
            origin: String::new(),
            linked_to: None,
            scope: None,
            codex_differs: false,
            unreadable: None,
            description_cut: false,
            description_es: None,
        }
    }
    fn fixture(entries: Vec<GuideEntry>, sets: Vec<GuideSet>) -> Arsenal {
        let guide = Guide {
            entries,
            sets: sets.clone(),
            truncated: false,
        };
        let inventory = Inventory {
            sources: vec![],
            items: vec![],
            truncated: false,
        };
        build(
            &guide,
            &inventory,
            &sets,
            &BTreeMap::new(),
            &OrderFile {
                version: 1,
                items: BTreeMap::new(),
            },
            "en",
        )
    }
    #[test]
    fn each_skill_knows_the_names_its_use_is_recorded_under() {
        let set = |key: &str, kind: &'static str, name: &str| GuideSet {
            key: key.into(), tool: "claude_code", kind, name: name.into(), version: String::new(), description: String::new(),
        };
        let mut codex = entry("only-codex", "mine", None);
        codex.tool = "codex";
        let arsenal = fixture(
            vec![entry("loose", "mine", None), entry("setup", "p", None), entry("pdf", "acc", None), entry("pdf", "mine", None), codex],
            vec![set("p", "plugin", "tool"), set("acc", "account", "Claude account")],
        );
        let names = |name: &str| arsenal.items.iter().find(|item| item.name == name).unwrap().recorded.iter().map(String::as_str).collect::<Vec<_>>();
        assert_eq!(names("loose"), ["loose"]);
        assert_eq!(names("setup"), ["tool:setup"]);
        assert_eq!(names("pdf"), ["anthropic-skills:pdf", "pdf"]);
        assert!(names("only-codex").is_empty());
    }
    #[test]
    fn packages_use_set_names_count_agent_families_and_argument_hints() {
        let set = GuideSet {
            key: "payload".into(),
            tool: "claude_code",
            kind: "plugin",
            name: "Package".into(),
            version: "1".into(),
            description: String::new(),
        };
        let repo = GuideSet { key: "repo".into(), kind: "repos", name: "Source checkout".into(), ..set.clone() };
        let mut own_agent = entry("const-d", "agents", None);
        own_agent.kind = "agent";
        let mut crew_a = entry("crew-a", "agents", None);
        let mut crew_b = entry("crew-b", "agents", None);
        let mut crew_c = entry("crew-c", "agents", None);
        crew_a.kind = "agent";
        crew_b.kind = "agent";
        crew_c.kind = "agent";
        let full = fixture(
            vec![
                entry("one", "payload", None),
                entry("two", "payload", None),
                entry("const-a", "mine", None),
                entry("const-b", "mine", None),
                entry("const-c", "mine", None),
                own_agent,
                crew_a,
                crew_b,
                crew_c,
                entry("hint", "mine", Some("[a|b·c|d]")),
                entry("hinted-plugin", "payload", Some("[a|b·c|d]")),
                entry("inside-repo", "repo", None),
            ],
            vec![set.clone(), repo],
        );
        assert_eq!(
            full.items
                .iter()
                .find(|i| i.name == "one")
                .unwrap()
                .package
                .as_deref(),
            Some("Package")
        );
        assert_eq!(
            full.items
                .iter()
                .find(|i| i.name == "const-a")
                .unwrap()
                .package
                .as_deref(),
            Some("const")
        );
        let hint = full.items.iter().find(|i| i.name == "hint").unwrap();
        assert_eq!(hint.package.as_deref(), Some("hint"));
        assert_eq!(hint.uses.len(), 4);
        let hinted_plugin = full.items.iter().find(|i| i.name == "hinted-plugin").unwrap();
        assert_eq!(hinted_plugin.package.as_deref(), Some("Package"));
        assert!(hinted_plugin.uses.is_empty());
        assert_eq!(full.items.iter().find(|i| i.name == "const-d").unwrap().package.as_deref(), Some("const"));
        assert_eq!(full.items.iter().find(|i| i.name == "inside-repo").unwrap().package, None);
        assert_eq!(full.items.iter().find(|i| i.name == "crew-a").unwrap().package.as_deref(), Some("crew"));
        let cross_tool = entry("one", "payload", None);
        let mut codex = cross_tool.clone();
        codex.tool = "codex";
        let combined = fixture(vec![cross_tool, codex], vec![set]);
        assert_eq!(combined.items.len(), 1);
        assert_eq!(combined.items[0].tools.len(), 2);
        assert_eq!(combined.items[0].package.as_deref(), Some("Package"));
    }

    #[test]
    fn groups_follow_the_tree_and_unknown_ids_are_unsorted() {
        let guide = Guide { entries: vec![entry("a", "mine", None), entry("b", "mine", None), entry("c", "mine", None), entry("d", "mine", None)], sets: vec![], truncated: false };
        let inventory = Inventory { sources: vec![], items: vec![], truncated: false };
        let mut placements = BTreeMap::new();
        placements.insert("skill/a".into(), Placement { theme: "security".into(), task: "security".into(), summary: "a".into() });
        placements.insert("skill/b".into(), Placement { theme: "Custom".into(), task: "Read".into(), summary: "b".into() });
        placements.insert("skill/c".into(), Placement { theme: "frontend".into(), task: "frontend".into(), summary: "c".into() });
        let result = build(&guide, &inventory, &[], &BTreeMap::new(), &OrderFile { version: 1, items: placements }, "en");
        assert_eq!(result.themes.iter().map(|theme| theme.name.as_str()).collect::<Vec<_>>(), ["frontend", "security", "Unsorted"]);
    }

    #[test]
    fn hook_name_is_script_and_description_is_event_without_command() {
        assert_eq!(hook_script_name("python3 /hooks/check.sh --token hidden"), Some("check.sh"));
        assert_eq!(hook_script_name("node ./hooks/format.mjs"), Some("format.mjs"));
    }
}
