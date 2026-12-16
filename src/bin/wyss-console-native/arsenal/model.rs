use wyss_console::{
    arsenal::{
        store::{Incoming, IncomingFile},
        sync::{Note, Status},
    },
};

use crate::t;

pub const TOOLS: [(&str, &str, wyss_console::agentconfig::ProviderId); 3] = [
    (
        "claude_code",
        "Anthropic · Claude Code",
        wyss_console::agentconfig::ProviderId::ClaudeCode,
    ),
    (
        "codex",
        "OpenAI · Codex",
        wyss_console::agentconfig::ProviderId::Codex,
    ),
    (
        "opencode",
        "OpenCode · OpenCode",
        wyss_console::agentconfig::ProviderId::Opencode,
    ),
];

pub fn notes(sync: &Status) -> [(&'static str, &[Note]); 4] {
    [
        (t!("Waiting"), &sync.pending),
        (t!("Conflicts kept both versions"), &sync.conflicts),
        (t!("Refused"), &sync.rejected),
        (t!("Deleted on another computer"), &sync.removed),
    ]
}

/// What a change received from another computer does here, in words.
pub fn incoming_change(incoming: &Incoming) -> &'static str {
    match (incoming.kind.as_str(), incoming.change.as_str()) {
        ("capability", "new") => t!("New capability"),
        ("capability", "revision") => t!("New revision of a capability you have"),
        ("capability", "restore") => t!("Goes back to an older revision you have"),
        ("metadata", "conflict_copy") => t!("Concurrent version available as a private copy"),
        ("metadata", "new") => t!("New Arsenal display file"),
        ("metadata", "deleted") => t!("Removes an Arsenal display file"),
        ("metadata", _) => t!("Replaces an Arsenal display file"),
        (_, "new") => t!("New launch settings"),
        (_, "deleted") => t!("Deletes launch settings"),
        (_, _) => t!("Changes launch settings"),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SyncRefresh {
    None,
    Inbox,
    Arsenal,
}

pub fn sync_refresh(
    previous_generation: u64,
    generation: u64,
    previous: &[Incoming],
    current: &[Incoming],
) -> SyncRefresh {
    if previous_generation != generation {
        SyncRefresh::Arsenal
    } else if previous != current {
        SyncRefresh::Inbox
    } else {
        SyncRefresh::None
    }
}

/// One received file as the list shows it; a script says so first.
pub fn incoming_file(file: &IncomingFile) -> (bool, String) {
    (file.script, format!("{} · {} B", file.path, file.size))
}

#[derive(Debug, PartialEq, Eq)]
pub enum SyncMark {
    Error,
    Receiving,
    Attention {
        conflicts: usize,
        refused: usize,
        removed: usize,
    },
    Published,
    Quiet,
}

pub fn sync_mark(sync: &Status, now: i64) -> SyncMark {
    let recent = |notes: &[Note]| {
        notes
            .iter()
            .filter(|note| now.saturating_sub(note.at) < 86400)
            .count()
    };
    if sync.error.is_some() {
        return SyncMark::Error;
    }
    if !sync.pending.is_empty() {
        return SyncMark::Receiving;
    }
    let (conflicts, refused, removed) = (
        recent(&sync.conflicts),
        recent(&sync.rejected),
        recent(&sync.removed),
    );
    if conflicts + refused + removed != 0 {
        return SyncMark::Attention {
            conflicts,
            refused,
            removed,
        };
    }
    if sync
        .peers
        .iter()
        .any(|peer| peer.applied_mine < peer.published_mine)
    {
        return SyncMark::Published;
    }
    SyncMark::Quiet
}

#[cfg(test)]
mod tests {
    use super::*;
    use wyss_console::arsenal::{self, store::SelectionInput, sync::Paths};


    #[test]
    fn received_changes_are_described_by_kind_and_scripts_are_marked() {
        let mut incoming = Incoming {
            object: "capability/x".into(),
            record: "r".into(),
            records: vec![],
            device: "d".into(),
            host: "peer".into(),
            kind: "capability".into(),
            name: "design".into(),
            change: "new".into(),
            files: vec![],
            scripts: false,
            received_at: 0,
        };
        assert_eq!(incoming_change(&incoming), "New capability");
        incoming.change = "revision".into();
        assert_eq!(
            incoming_change(&incoming),
            "New revision of a capability you have"
        );
        incoming.kind = "preset".into();
        incoming.change = "deleted".into();
        assert_eq!(incoming_change(&incoming), "Deletes launch settings");
        incoming.kind = "selection".into();
        incoming.change = "changed".into();
        assert_eq!(incoming_change(&incoming), "Changes launch settings");
        incoming.kind = "metadata".into();
        assert_eq!(incoming_change(&incoming), "Replaces an Arsenal display file");
        incoming.change = "new".into();
        assert_eq!(incoming_change(&incoming), "New Arsenal display file");
        incoming.change = "deleted".into();
        assert_eq!(incoming_change(&incoming), "Removes an Arsenal display file");
        let file = IncomingFile {
            path: "scripts/run.sh".into(),
            size: 12,
            script: true,
        };
        assert_eq!(incoming_file(&file), (true, "scripts/run.sh · 12 B".into()));
    }
    #[test]
    fn a_later_retry_that_applies_a_file_refreshes_the_arsenal() {
        assert_eq!(sync_refresh(0, 1, &[], &[]), SyncRefresh::Arsenal);
        assert_eq!(sync_refresh(1, 1, &[], &[]), SyncRefresh::None);
    }

    #[test]
    fn distinguishes_pending_acknowledgments_and_recent_notes() {
        let mut status = Status::default();
        let note = Note {
            at: 1,
            kind: "selection".into(),
            name: "Test".into(),
            detail: String::new(),
        };
        status.conflicts.push(note.clone());
        assert_eq!(
            sync_mark(&status, 2),
            SyncMark::Attention {
                conflicts: 1,
                refused: 0,
                removed: 0
            }
        );
        assert_eq!(sync_mark(&status, 86401), SyncMark::Quiet);
        status.peers.push(arsenal::sync::Peer {
            host: "peer".into(),
            device: "peer".into(),
            last_heard: None,
            applied_mine: 2,
            published_mine: 3,
        });
        assert_eq!(sync_mark(&status, 86401), SyncMark::Published);
        status.pending.push(note);
        assert_eq!(sync_mark(&status, 86401), SyncMark::Receiving);
        status.error = Some("error".into());
        assert_eq!(sync_mark(&status, 86401), SyncMark::Error);
    }

    #[test]
    fn selection_save_round_trip_and_sync_in_fixture() {
        crate::personalization_round_trip("arsenal", "arsenal::model::tests::selection_save_child");
    }

    #[test]
    fn selection_save_child() {
        let Some(root) = crate::personalization_child_root("arsenal") else {
            return;
        };
        let paths = Paths::from_env().unwrap();
        assert_eq!(paths.shared, root.join("data/wyss-console-sync/arsenal"));
        std::fs::create_dir_all(paths.shared.parent().unwrap()).unwrap();
        assert_eq!(paths.local, root.join("state/wyss-console/arsenal-sync"));
        assert_eq!(
            arsenal::environment::directory().unwrap(),
            root.join("data/wyss-console/arsenal")
        );
        let (mut store, directory) = arsenal::open().unwrap();
        assert_eq!(directory, root.join("data/wyss-console/arsenal"));
        let saved = store
            .save_selection(&SelectionInput {
                id: None,
                name: "Example".into(),
                provider: "codex".into(),
                items: vec![],
                composites: vec![],
            })
            .unwrap();
        drop(store);
        let mut store = arsenal::open_read_only().unwrap();
        assert_eq!(
            store.selections().unwrap().as_slice(),
            std::slice::from_ref(&saved)
        );
        assert!(store.delete_selection(&saved.id).is_err());
        drop(store);
        let (mut store, _) = arsenal::open().unwrap();
        let status = arsenal::sync::reconcile(&mut store, &paths, "fixture").unwrap();
        assert_eq!(status.published, 1);
        assert_eq!(arsenal::sync::read_status(&paths, "fixture").published, 1);
    }
}
