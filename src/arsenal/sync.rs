//! Arsenal synchronization between the owner's computers.
//!
//! Each computer keeps its own Arsenal database. What they share is a folder that a file
//! synchronizer (Syncthing) replicates: `v1/devices/<device>/r-<seq>.json`, an append-only journal
//! that only its own device writes, and `v1/blobs/<sha256>`, file contents addressed by their digest.
//! Nothing in the folder is ever rewritten by two computers, so the synchronizer has nothing to
//! conflict over; a database file never travels.
//!
//! A record says "this object is now this", and names the version it was made from (`base`).
//! The versions of an object that no record replaced are its heads. One head is the object. Several
//! heads with different contents are a conflict, kept, never decided by losing one: the order below
//! picks the head the object shows, the others stay (a capability keeps them as older revisions,
//! a preset or selection gets a copy named "(conflict)"), and a merge record ends the conflict.
//! A deletion never wins over an edit. The same set of records gives every computer the same result.
//!
//! What arrives is checked as an import from disk is: the store's own validation, and no file that
//! is a credential by its name or its content. Then it waits: a change another computer made (a
//! capability, a revision, a preset or selection, a deletion) is held, outside the library, until
//! the owner accepts it; a refused version is never offered again. Nothing received is run;
//! receiving changes no provider's files.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use nix::port::fd::AsRawFd;
use nix::port::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::store::{
    self, Error as StoreError, Incoming, IncomingFile, Item, NewCapability, PresetInput,
    SelectionInput, Store, SyncCapability,
};
use crate::agentconfig::catalogue::{
    MAX_FILE_BYTES, MAX_FILES, MAX_TREE_BYTES, is_script, unsafe_file,
};

pub const SCHEMA: &str = "wyss.arsenal.sync.v1";
const METADATA_SCHEMA: &str = "wyss.arsenal.sync.metadata.v1";
const LIBRARY_DEVICES: &str = "devices";
const METADATA_DEVICES: &str = "metadata-devices";

#[path = "sync_metadata.rs"]
pub(super) mod metadata;
/// A record lists file digests, never contents.
const MAX_RECORD_BYTES: u64 = 256 * 1024;
const MAX_DEVICES: usize = 16;
/// Entries read from one folder of the shared folder, and records and bytes read in all: past
/// them a run fails closed and applies nothing, rather than reading without end.
const MAX_DEVICE_ENTRIES: usize = 64;
const MAX_DIR_ENTRIES: usize = 60_000;
const MAX_RECORDS: usize = 5_000;
const MAX_RECORDS_BYTES: u64 = 4 * 1024 * 1024;
/// File contents read in one run; what does not fit is applied by the next run.
const MAX_BLOB_BYTES_PER_RUN: u64 = 256 * 1024 * 1024;
const MORE_NEXT_RUN: &str = "more to apply; continues in the next run";
const MAX_MERGED: usize = 16;
/// This computer's bookkeeping file, read and written whole.
const MAX_STATE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_NOTES: usize = 50;
/// Bad blobs kept aside for inspection; past either limit a bad blob is only removed.
const MAX_QUARANTINE: usize = 64;
const MAX_QUARANTINE_BYTES: u64 = 64 * 1024 * 1024;
/// Rounds of apply-and-publish in one reconciliation; a conflict needs at most two.
const ROUNDS: usize = 4;

// ---------------------------------------------------------------------------------------------
// The shared format

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: String,
    pub device: String,
    pub host: String,
    pub seq: u64,
    pub at: i64,
    /// `capability/<identity>`, `preset/<uuid>` or `selection/<uuid>`.
    pub object: String,
    /// The version this one was made from: `<device>:<seq>`.
    pub base: Option<String>,
    /// Other heads this version replaces: a merge.
    #[serde(default)]
    pub merged: Vec<String>,
    pub body: Body,
}

impl Record {
    pub fn id(&self) -> String {
        format!("{}:{}", self.device, self.seq)
    }

    /// The digest of the record as parsed: the same fields give the same digest.
    pub fn digest(&self) -> String {
        store::digest(&serde_json::to_vec(self).unwrap_or_default())
    }

    /// What an owner's decision is bound to: this version, with this content. A different body
    /// under the same `device:seq` is a different version and waits again.
    pub fn decision_key(&self) -> String {
        format!("{}#{}", self.id(), self.digest())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Body {
    Capability(CapabilityBody),
    Preset(PresetBody),
    Selection(SelectionBody),
    Metadata(Option<MetadataBlob>),
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityBody {
    pub provider: String,
    pub source: String,
    pub kind: String,
    pub name: String,
    pub description: String,
    pub origin: String,
    pub tree_hash: String,
    pub files: Vec<FileRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRef {
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataBlob {
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetBody {
    pub name: String,
    pub description: String,
    pub items: Vec<SharedItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionBody {
    pub name: String,
    pub provider: String,
    pub items: Vec<SharedItem>,
    pub composites: Vec<String>,
}

/// A capability by identity, and a pinned revision by content: local ids and revision numbers
/// differ from one computer to the other.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedItem {
    pub identity: String,
    pub tree_hash: Option<String>,
}

/// What each computer has applied of the others, written only by its owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Applied {
    schema: String,
    device: String,
    host: String,
    at: i64,
    /// For each device, the highest sequence number whose records are all applied.
    seen: BTreeMap<String, u64>,
}

// ---------------------------------------------------------------------------------------------
// Status, as the window shows it

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    pub enabled: bool,
    pub folder: String,
    pub device: String,
    pub host: String,
    /// Bumped each time synchronization changed this computer's library.
    pub generation: u64,
    pub last_run: Option<i64>,
    pub last_success: Option<i64>,
    pub error: Option<String>,
    /// Records this computer published and that are waiting for no one.
    pub published: u64,
    pub pending: Vec<Note>,
    pub conflicts: Vec<Note>,
    pub rejected: Vec<Note>,
    /// Presets and selections deleted here because another computer deleted them, each with
    /// where its copy is kept.
    pub removed: Vec<Note>,
    pub peers: Vec<Peer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub at: i64,
    pub kind: String,
    pub name: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Peer {
    pub device: String,
    pub host: String,
    /// When its last record or acknowledgment was written there.
    pub last_heard: Option<i64>,
    /// How many of this computer's records it has applied, of how many this computer published.
    pub applied_mine: u64,
    pub published_mine: u64,
}

// ---------------------------------------------------------------------------------------------
// Where things are

#[derive(Debug, Clone)]
pub struct Paths {
    /// The synchronized folder (`…/wyss-console-sync/arsenal`).
    pub shared: PathBuf,
    /// This computer's own bookkeeping, never synchronized.
    pub local: PathBuf,
    /// The local Arsenal directory holding the two display metadata files.
    pub metadata: Option<PathBuf>,
}

impl Paths {
    /// The folders for this account, or `None` when synchronization is switched off with
    /// `WYSS_ARSENAL_SYNC=off` or the home directory is unknown.
    pub fn from_env() -> Option<Self> {
        if std::env::var("WYSS_ARSENAL_SYNC").is_ok_and(|value| value == "off") {
            return None;
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())?;
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"));
        let state = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".local/state"));
        Some(Self {
            shared: data.join("wyss-console-sync/arsenal"),
            local: state.join("wyss-console/arsenal-sync"),
            metadata: super::environment::directory(),
        })
    }

    fn root(&self) -> PathBuf {
        self.shared.join("v1")
    }
    #[cfg(test)]
    fn devices(&self) -> PathBuf {
        self.root().join("devices")
    }
    #[cfg(test)]
    fn blobs(&self) -> PathBuf {
        self.root().join("blobs")
    }
    fn staging(&self) -> PathBuf {
        self.local.join("staging")
    }
}

// ---------------------------------------------------------------------------------------------
// This computer's bookkeeping

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Local {
    device: String,
    next_seq: u64,
    /// For each object, the version this computer's library was last brought to, and its content.
    objects: BTreeMap<String, Synced>,
    /// Record ids whose content was refused here, with why. They are not tried again.
    refused: BTreeMap<String, String>,
    conflicts: Vec<Note>,
    rejected: Vec<Note>,
    #[serde(default)]
    removed: Vec<Note>,
    generation: u64,
    last_success: Option<i64>,
    /// Every record this computer published, by id, with its digest. The shared folder is
    /// writable by every computer that shares it, so a record under this device's name is this
    /// computer's only when this private diary says so. If saved bookkeeping lacks a diary,
    /// Sync initializes it from this device's journal.
    #[serde(default)]
    published: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    metadata_seen: BTreeSet<String>,
}

impl Local {
    /// Whether this computer published `record` exactly as it reads now.
    fn is_mine(&self, record: &Record) -> bool {
        record.device == self.device
            && self
                .published
                .as_ref()
                .and_then(|diary| diary.get(&record.id()))
                .is_some_and(|digest| *digest == record.digest())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Synced {
    record: Option<String>,
    content: String,
}

const ABSENT: &str = "absent";
const DELETED: &str = "deleted";

// ---------------------------------------------------------------------------------------------
// Reconciliation

/// Brings the shared folder and this computer's library to the same state: what others published
/// is applied here, what changed here is published. Safe to run at any time and any number of
/// times; one that is interrupted leaves both sides consistent and the next one continues.
pub fn reconcile(store: &mut Store, paths: &Paths, host: &str) -> Result<Status, String> {
    reconcile_with_budget(store, paths, host, MAX_BLOB_BYTES_PER_RUN)
}

fn reconcile_with_budget(
    store: &mut Store,
    paths: &Paths,
    host: &str,
    budget: u64,
) -> Result<Status, String> {
    reconcile_at(store, paths, host, budget, &mut |_| {})
}

/// Where a run is, for tests that change the shared folder or stop the run at that moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Point {
    /// A round read the shared folder; what it applies is what it read.
    Scanned,
    /// A round applied what it read to the library, before its bookkeeping is saved.
    Applied,
    /// Every round is done; the acknowledgment is next.
    BeforeAck,
}

fn reconcile_at(
    store: &mut Store,
    paths: &Paths,
    host: &str,
    budget: u64,
    at: &mut dyn FnMut(Point),
) -> Result<Status, String> {
    for dir in [&paths.local, &paths.staging()] {
        make_dir(dir).map_err(|e| format!("folder: {e}"))?;
    }
    for parts in [["v1", "devices"], ["v1", "blobs"]] {
        Dir::open(paths, &parts, true)?;
    }
    let lock = File::create(paths.local.join("lock")).map_err(|e| format!("lock: {e}"))?;
    let _guard = nix::fcntl::Flock::lock(lock, nix::fcntl::FlockArg::LockExclusiveNonblock)
        .map_err(|_| "busy".to_owned())?;
    // No preset, selection or settings file changes under a run: what it compared is what it writes.
    let _library = store.hold().map_err(store_text)?;
    let _settings = match &paths.metadata {
        Some(directory) => Some(super::lock::hold(directory).map_err(|e| format!("lock: {e}"))?),
        None => None,
    };
    let mut local = load_local(paths)?;
    let mut cache = Cache::new();
    if local.published.is_none() {
        let (records, _) = read_records_cached(paths, &mut cache)?;
        local.published = Some(migrate_diary(store, &local, &records)?);
        save_local(paths, &local)?;
    }
    let host = clean_host(host);
    let metadata = metadata::reconcile(store, paths, &host, &local.device);
    let metadata_offers = metadata
        .as_ref()
        .map(|(_, offers)| offers.as_slice())
        .unwrap_or_default();
    let journal =
        Dir::open(paths, &["v1", "devices", &local.device], true)?.ok_or("folder: unavailable")?;
    let before = local.generation;
    let mut published = 0_u64;
    let mut blob_reads = BlobReads::new(budget);
    let mut deferred: BTreeMap<String, Note> = BTreeMap::new();
    // Objects whose received change waits for the owner: not applied and not acknowledged.
    let mut held = BTreeSet::new();
    let mut last_applied_records = Vec::new();
    for _ in 0..ROUNDS {
        let (records, refused_files) = read_records_cached(paths, &mut cache)?;
        at(Point::Scanned);
        note_rejected(&mut local, &refused_files);
        let views = materialize(&records);
        deferred.clear();
        held.clear();
        let mut wrote = apply_and_publish(
            store,
            paths,
            &journal,
            &host,
            &mut local,
            &records,
            &views,
            &mut deferred,
            &mut held,
            &mut blob_reads,
            metadata_offers.to_vec(),
        )?;
        at(Point::Applied);
        for (key, view) in &views {
            if !view.complete {
                let detail = "journal history is missing parents or has invalid causal references; wait for transport or repair the source journal";
                deferred
                    .entry(key.clone())
                    .and_modify(|pending| {
                        pending.detail.push_str("; ");
                        pending.detail.push_str(detail);
                    })
                    .or_insert_with(|| {
                        note(kind_of(key), &object_name(&records[view.chosen]), detail)
                    });
            }
        }
        last_applied_records = records;
        let (records, _) = read_records_cached(paths, &mut cache)?;
        let views = materialize(&records);
        wrote += resolve_conflicts(
            store, paths, &journal, &host, &mut local, &records, &views, &held,
        )?;
        published += wrote;
        save_local(paths, &local)?;
        if wrote == 0 {
            break;
        }
    }
    at(Point::BeforeAck);
    let (records, _) = read_records_cached(paths, &mut cache)?;
    // Acknowledge only records from the final apply pass, not records received after it.
    write_applied(
        paths,
        &journal,
        &host,
        &local,
        &last_applied_records,
        &deferred,
        &held,
    )?;
    if local.generation != before || published > 0 {
        save_local(paths, &local)?;
    }
    local.last_success = Some(now());
    save_local(paths, &local)?;
    let mut status = status(
        paths,
        &host,
        &local,
        &records,
        deferred.into_values().collect(),
        LIBRARY_DEVICES,
    );
    metadata::merge_status(&mut status, metadata.map(|(status, _)| status));
    if paths.metadata.is_some() {
        // A computer that writes no settings journal runs a version that cannot receive them.
        for peer in &status.peers {
            let journal = paths.shared.join("v1").join(METADATA_DEVICES).join(&peer.device);
            if !journal.is_dir() {
                status.pending.push(note(
                    "device",
                    &peer.host,
                    "runs an older version: settings do not reach it; install the same version",
                ));
            }
        }
    }
    Ok(status)
}

/// A cheap change detector for an open Arsenal view. Contents are validated
/// by reconciliation, never by this probe.
#[derive(Debug, PartialEq, Eq)]
pub struct InputStamp(Vec<Option<FileStamp>>);

pub fn input_stamp(paths: &Paths) -> Result<InputStamp, String> {
    use nix::port::fs::MetadataExt;
    let stamp = |meta: nix::port::fs::Meta| (meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec());
    let mut stamps = Vec::new();
    if let Some(directory) = &paths.metadata {
        // The library database too: a preset or selection saved here has to leave on its own.
        for name in metadata::FILES
            .into_iter()
            .chain(["arsenal.sqlite", "arsenal.sqlite-wal"])
        {
            stamps.push(nix::port::fs::lmeta(directory.join(name)).ok().map(stamp));
        }
    }
    for folder in ["blobs", LIBRARY_DEVICES, METADATA_DEVICES] {
        let dir = Dir::open(paths, &["v1", folder], false)?;
        stamps.push(
            dir.as_ref()
                .and_then(|dir| nix::port::fs::fmeta(&dir.file).ok())
                .map(stamp),
        );
        if let Some(dir) = dir
            && folder != "blobs"
        {
            let mut names = dir.names(MAX_DEVICE_ENTRIES)?;
            names.sort();
            for name in names.iter().filter(|name| device_ok(name)) {
                let child = dir.child(name, false)?;
                stamps.push(
                    child
                        .and_then(|child| nix::port::fs::fmeta(&child.file).ok())
                        .map(stamp),
                );
            }
        }
    }
    Ok(InputStamp(stamps))
}

/// The current status without changing anything, for a window that opens before the first run.
pub fn read_status(paths: &Paths, host: &str) -> Status {
    let host = clean_host(host);
    match load_local_existing(paths) {
        Some(local) => {
            let mut status = match read_records(paths) {
                Ok((records, _)) => {
                    status(paths, &host, &local, &records, Vec::new(), LIBRARY_DEVICES)
                }
                Err(error) => Status {
                    error: Some(error),
                    ..status(paths, &host, &local, &[], Vec::new(), LIBRARY_DEVICES)
                },
            };
            metadata::merge_status(&mut status, metadata::read_status(paths, &host));
            status.last_run = None;
            status
        }
        None => Status {
            enabled: true,
            folder: display(&paths.shared),
            host,
            ..Status::default()
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_and_publish(
    store: &mut Store,
    paths: &Paths,
    journal: &Dir,
    host: &str,
    local: &mut Local,
    records: &[Record],
    views: &BTreeMap<String, View>,
    deferred: &mut BTreeMap<String, Note>,
    held: &mut BTreeSet<String>,
    blob_reads: &mut BlobReads,
    mut offers: Vec<Incoming>,
) -> Result<u64, String> {
    let mut wrote = 0;
    // Capabilities first: presets and selections refer to them.
    let mine = store.sync_capabilities().map_err(store_text)?;
    let by_identity: BTreeMap<String, SyncCapability> = mine
        .into_iter()
        .map(|capability| (capability.identity.clone(), capability))
        .collect();
    let mut keys: BTreeSet<String> = by_identity
        .keys()
        .map(|identity| format!("capability/{identity}"))
        .collect();
    keys.extend(
        views
            .keys()
            .filter(|key| key.starts_with("capability/"))
            .cloned(),
    );
    for key in &keys {
        let identity = &key["capability/".len()..];
        let here = by_identity.get(identity);
        let content = here.map_or(ABSENT.to_owned(), |c| format!("tree:{}", current_tree(c)));
        let view = views.get(key);
        let known = local.objects.get(key).cloned();
        let synced = match &known {
            None => received(records, view, &content, None),
            Some(s) if here.is_some() && s.content != content => {
                received(records, view, &content, Some(s)).or(known.clone())
            }
            Some(_) => known.clone(),
        };
        let synced_content = synced.as_ref().map_or(ABSENT, |s| s.content.as_str());
        // A matching current tree still needs any history delivered later.
        let dirty = content != synced_content && here.is_some();
        if dirty {
            let capability = here.expect("dirty means present");
            let base = synced.as_ref().and_then(|s| s.record.clone());
            let id = if base.is_none() && view.is_none() {
                publish_history(store, paths, journal, host, local, key, capability)?
            } else {
                let current = revision_of(capability, capability.current);
                publish_capability(
                    store,
                    paths,
                    journal,
                    host,
                    local,
                    key,
                    capability,
                    current,
                    base.clone(),
                    equivalent_heads(records, view, synced_content, base.as_deref())?,
                )?
            };
            wrote += 1;
            local.objects.insert(
                key.clone(),
                Synced {
                    record: Some(id),
                    content,
                },
            );
            continue;
        }
        let Some(view) = view else { continue };
        let chosen = &records[view.chosen];
        // What another computer sends waits for the owner, unless this library already holds it
        // (the chosen version as its current one, any other version among its revisions).
        let current = store.current(identity).map_err(store_text)?;
        let mut excluded = BTreeSet::new();
        let mut undecided = Vec::new();
        for record in view.all.iter().map(|&i| &records[i]) {
            let Body::Capability(body) = &record.body else {
                continue;
            };
            if local.is_mine(record) {
                continue;
            }
            let harmless = match &current {
                None => false,
                Some(current) if record.id() == chosen.id() => current.tree_hash == body.tree_hash,
                Some(current) => store
                    .tree_revision(&current.id, &body.tree_hash)
                    .map_err(store_text)?
                    .is_some(),
            };
            if harmless {
                continue;
            }
            match decision(store, &record.decision_key())? {
                Some(true) => {}
                Some(false) => {
                    excluded.insert(record.id());
                }
                None => {
                    excluded.insert(record.id());
                    undecided.push(record);
                }
            }
        }
        if !undecided.is_empty() {
            if view.conflict {
                for record in undecided {
                    offers.push(offer_capability(store, local, key, record, &[record], current.as_ref())?);
                }
            } else {
                offers.push(offer_capability(store, local, key, chosen, &undecided, current.as_ref())?);
            }
            held.insert(key.clone());
        }
        if excluded.contains(&chosen.id()) {
            continue;
        }
        let previously_refused: BTreeSet<String> = view
            .all
            .iter()
            .map(|&i| records[i].id())
            .filter(|id| local.refused.contains_key(id))
            .collect();
        let result = apply_capability_records(
            store,
            paths,
            records,
            view,
            &excluded,
            blob_reads,
            &mut local.refused,
            &mut local.generation,
        );
        for record in view.all.iter().map(|&i| &records[i]) {
            if record.id() != chosen.id()
                && !previously_refused.contains(&record.id())
                && let Some(why) = local.refused.get(&record.id())
            {
                push_note(
                    &mut local.rejected,
                    note(
                        "capability",
                        &object_name(record),
                        &format!("{why} (from {})", record.host),
                    ),
                );
            }
        }
        // Even an incomplete history import may have committed revisions (and the first
        // revision implicitly becomes current). Checkpoint that state before retrying.
        let after = store.current(identity).map_err(store_text)?;
        if let Some(after) = &after {
            local.objects.insert(
                key.clone(),
                Synced {
                    record: synced.as_ref().and_then(|s| s.record.clone()),
                    content: format!("tree:{}", after.tree_hash),
                },
            );
        }
        match result {
            Ok(tree) => {
                local.objects.insert(
                    key.clone(),
                    Synced {
                        record: Some(chosen.id()),
                        content: format!("tree:{tree}"),
                    },
                );
            }
            Err(Applying::Wait(why)) => {
                deferred.insert(key.clone(), note("capability", &object_name(chosen), why));
            }
            Err(Applying::Refuse(why)) => {
                local.refused.insert(chosen.id(), why.clone());
                push_note(
                    &mut local.rejected,
                    note(
                        "capability",
                        &object_name(chosen),
                        &format!("{why} (from {})", chosen.host),
                    ),
                );
            }
            Err(Applying::Fail(why)) => return Err(why),
        }
    }

    // Presets and selections, against the library as it is now.
    let capabilities = store.sync_capabilities().map_err(store_text)?;
    let identities: BTreeMap<String, &SyncCapability> = capabilities
        .iter()
        .map(|c| (c.identity.clone(), c))
        .collect();
    let objects = library_objects(store, &capabilities)?;
    let mut keys: BTreeSet<String> = objects.keys().cloned().collect();
    keys.extend(
        views
            .keys()
            .filter(|key| key.starts_with("preset/") || key.starts_with("selection/"))
            .cloned(),
    );
    keys.extend(
        local
            .objects
            .keys()
            .filter(|key| key.starts_with("preset/") || key.starts_with("selection/"))
            .cloned(),
    );
    for key in &keys {
        let here = objects.get(key);
        let content = here.map(content_of);
        let known = local.objects.get(key).cloned();
        let observed = content.clone().unwrap_or_else(|| DELETED.to_owned());
        let synced = match &known {
            None => content
                .as_ref()
                .and_then(|content| received(records, views.get(key), content, None)),
            Some(s) if s.content != observed => {
                received(records, views.get(key), &observed, Some(s)).or(known.clone())
            }
            Some(_) => known.clone(),
        };
        if synced != known
            && let Some(synced) = &synced
        {
            local.objects.insert(key.clone(), synced.clone());
        }
        let synced_content = synced.as_ref().map(|s| s.content.clone());
        let edited = match (&content, &synced_content) {
            (Some(content), Some(synced)) => content != synced,
            (Some(_), None) => true,
            // Gone here after being here: deleted here.
            (None, Some(synced)) => synced != DELETED && synced != ABSENT,
            (None, None) => false,
        };
        let view = views.get(key);
        if edited {
            let base = synced.as_ref().and_then(|s| s.record.clone());
            let body = here.cloned().unwrap_or(Body::Deleted);
            let id = publish(
                paths,
                journal,
                host,
                local,
                key,
                base.clone(),
                equivalent_heads(
                    records,
                    view,
                    synced_content.as_deref().unwrap_or(ABSENT),
                    base.as_deref(),
                )?,
                body.clone(),
            )?;
            wrote += 1;
            local.objects.insert(
                key.clone(),
                Synced {
                    record: Some(id),
                    content: content.unwrap_or_else(|| DELETED.to_owned()),
                },
            );
            continue;
        }
        let Some(view) = view else { continue };
        if !view.complete {
            continue;
        }
        let chosen = &records[view.chosen];
        // A conflict whose shown version needs no decision here can still have a losing version
        // from another computer the owner has not decided on. Ending the conflict keeps that
        // version as a copy, so it waits here, offered, rather than leaving the merge waiting
        // for a decision nothing asks for.
        let chosen_settled = local.is_mine(chosen)
            || decision(store, &chosen.decision_key())?.is_some()
            || content.as_deref() == Some(content_of(&chosen.body).as_str());
        if view.conflict && chosen_settled {
            let here_content = synced.as_ref().map(|s| s.content.clone());
            for head in view.heads.iter().map(|&i| &records[i]) {
                if head.id() == chosen.id()
                    || local.is_mine(head)
                    || here_content.as_deref() == Some(content_of(&head.body).as_str())
                    || decision(store, &head.decision_key())?.is_some()
                {
                    continue;
                }
                let change = match (&head.body, here) {
                    (Body::Deleted, _) => "deleted",
                    (_, Some(_)) => "changed",
                    (_, None) => "new",
                };
                offers.push(offer(
                    local,
                    key,
                    head,
                    vec![head.decision_key()],
                    change,
                    object_name(head),
                    Vec::new(),
                    false,
                ));
                held.insert(key.clone());
            }
        }
        if synced.as_ref().is_some_and(|s| {
            s.record.as_deref() == Some(chosen.id().as_str())
                && s.content == content_of(&chosen.body)
                && (chosen.body != Body::Deleted || local.is_mine(chosen) || chosen.device != local.device)
        }) {
            continue;
        }
        let harmless = match (&chosen.body, here) {
            (Body::Deleted, None) => chosen.device != local.device,
            (body, Some(here)) => content_of(body) == content_of(here),
            _ => false,
        };
        if !local.is_mine(chosen) && !harmless {
            match decision(store, &chosen.decision_key())? {
                Some(true) => {}
                Some(false) => continue,
                None => {
                    let change = match (&chosen.body, here) {
                        (Body::Deleted, _) => "deleted",
                        (_, Some(_)) => "changed",
                        (_, None) => "new",
                    };
                    let name = here.map_or_else(|| object_name(chosen), body_name);
                    offers.push(offer(
                        local,
                        key,
                        chosen,
                        vec![chosen.decision_key()],
                        change,
                        name,
                        Vec::new(),
                        false,
                    ));
                    held.insert(key.clone());
                    continue;
                }
            }
        }
        match &chosen.body {
            Body::Deleted => {
                let id = &key[key.find('/').map_or(0, |i| i + 1)..];
                if let Some(body) = here {
                    // What another computer deletes stays recoverable here.
                    let kept = keep_deleted(paths, key, body)?;
                    push_note(
                        &mut local.removed,
                        note(
                            kind_of(key),
                            &body_name(body),
                            &format!("deleted on {}; a copy is kept in {kept}", chosen.host),
                        ),
                    );
                    let removed = if key.starts_with("preset/") {
                        store.delete_preset(id)
                    } else {
                        store.delete_selection(id)
                    };
                    match removed {
                        Ok(()) | Err(StoreError::NotFound) => {}
                        Err(error) => return Err(store_text(error)),
                    }
                    local.generation += 1;
                }
                local.objects.insert(
                    key.clone(),
                    Synced {
                        record: Some(chosen.id()),
                        content: DELETED.to_owned(),
                    },
                );
            }
            body => {
                let Some(items) = local_items(store, body_items(body), &identities)? else {
                    deferred.insert(
                        key.clone(),
                        note(
                            kind_of(key),
                            &object_name(chosen),
                            "waiting for a capability it uses",
                        ),
                    );
                    continue;
                };
                let id = &key[key.find('/').map_or(0, |i| i + 1)..];
                let written = match body {
                    Body::Preset(preset) => store.put_preset(
                        id,
                        &PresetInput {
                            id: None,
                            name: preset.name.clone(),
                            description: preset.description.clone(),
                            items,
                        },
                    ),
                    Body::Selection(selection) => store.put_selection(
                        id,
                        &SelectionInput {
                            id: None,
                            name: selection.name.clone(),
                            provider: selection.provider.clone(),
                            items,
                            composites: selection.composites.clone(),
                        },
                    ),
                    _ => Err(StoreError::Invalid),
                };
                match written {
                    Ok(()) => {
                        local.generation += 1;
                        local.objects.insert(
                            key.clone(),
                            Synced {
                                record: Some(chosen.id()),
                                content: content_of(body),
                            },
                        );
                    }
                    Err(StoreError::Invalid) => {
                        local.refused.insert(chosen.id(), "invalid".into());
                        push_note(
                            &mut local.rejected,
                            note(kind_of(key), &object_name(chosen), "invalid"),
                        );
                    }
                    Err(error) => return Err(store_text(error)),
                }
            }
        }
    }
    store.replace_incoming(&offers).map_err(store_text)?;
    Ok(wrote)
}

/// The owner's decision on a received record.
fn decision(store: &Store, record: &str) -> Result<Option<bool>, String> {
    #[cfg(test)]
    if tests::ACCEPT_ALL.with(std::cell::Cell::get) {
        return Ok(Some(true));
    }
    store.decision(record).map_err(store_text)
}

/// Holds received versions of a capability for the owner: the chosen one when it is among them,
/// the newest otherwise, with the files it brings.
fn offer_capability(
    store: &Store,
    local: &Local,
    key: &str,
    chosen: &Record,
    undecided: &[&Record],
    current: Option<&store::Current>,
) -> Result<Incoming, String> {
    let shown = undecided
        .iter()
        .find(|r| r.id() == chosen.id())
        .or(undecided.last())
        .expect("something is undecided");
    let Body::Capability(body) = &shown.body else {
        unreachable!("only capabilities are offered here");
    };
    let change = match current {
        None => "new",
        Some(current) => {
            if store
                .tree_revision(&current.id, &body.tree_hash)
                .map_err(store_text)?
                .is_some()
            {
                "restore"
            } else {
                "revision"
            }
        }
    };
    let files = body
        .files
        .iter()
        .map(|file| IncomingFile {
            path: file.path.clone(),
            size: file.size,
            script: is_script(&file.path),
        })
        .collect();
    // Accepting stores the older versions too: a script in any of them counts.
    let scripts = undecided.iter().any(|record| match &record.body {
        Body::Capability(body) => body.files.iter().any(|file| is_script(&file.path)),
        _ => false,
    });
    Ok(offer(
        local,
        key,
        shown,
        undecided.iter().map(|r| r.decision_key()).collect(),
        change,
        body.name.clone(),
        files,
        scripts,
    ))
}

/// `ids` are decision keys (`Record::decision_key`). A record under this device's name that the
/// diary does not hold keeps that name: the window says it claims to come from this computer.
#[allow(clippy::too_many_arguments)]
fn offer(
    local: &Local,
    key: &str,
    record: &Record,
    ids: Vec<String>,
    change: &str,
    name: String,
    files: Vec<IncomingFile>,
    scripts: bool,
) -> Incoming {
    debug_assert!(!local.is_mine(record));
    Incoming {
        object: key.to_owned(),
        record: record.decision_key(),
        records: ids,
        device: record.device.clone(),
        host: record.host.clone(),
        kind: kind_of(key).to_owned(),
        name,
        change: change.to_owned(),
        scripts,
        files,
        received_at: now(),
    }
}

/// What other computers sent and waits for the owner here.
pub fn incoming(store: &Store) -> Result<Vec<Incoming>, String> {
    store.incoming().map_err(store_text)
}

/// A bounded preview of validated incoming display entries.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MetadataPreview {
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
    pub omitted: usize,
    pub entries: String,
}

pub fn preview_metadata(store: &Store, paths: &Paths, offer: &Incoming) -> Result<MetadataPreview, String> {
    metadata::preview(store, paths, offer)
}

/// Accepts or refuses what is held for `object`, then reconciles, so an accepted change is
/// applied now. A refused one is never offered again; its sender sees it acknowledged.
/// The displayed offer's record keys must still match those in the inbox.
/// The outer error is the decision; the inner one is applying it, which a later run retries.
pub fn decide(
    store: &mut Store,
    paths: &Paths,
    host: &str,
    offer: &Incoming,
    accept: bool,
) -> Result<Result<Status, String>, String> {
    if accept && offer.kind == "metadata" && !metadata::baseline_is_current(paths, offer)? {
        let _ = reconcile(store, paths, host);
        return Err("the local metadata changed; review the received version again".into());
    }
    store.decide(offer, accept).map_err(store_text)?;
    let result = reconcile(store, paths, host);
    if offer.kind == "metadata"
        && let Ok(status) = &result
    {
        if let Some(error) = &status.error {
            return Ok(Err(error.clone()));
        }
        if accept && !metadata::was_applied(paths, &offer.record) {
            if let Some(note) = status
                .pending
                .iter()
                .find(|note| note.kind == "metadata" && note.name == offer.name)
            {
                if note.detail == metadata::STALE {
                    let _ = reconcile(store, paths, host);
                    return Err(metadata::STALE.into());
                }
                return Ok(Err(note.detail.clone()));
            }
            for approval in &offer.records {
                store.forget_metadata_approval(approval).map_err(store_text)?;
            }
            return Err(
                "the local metadata or the received version changed; review it again".into(),
            );
        }
    }
    Ok(result)
}

/// Reconciles and applies everything that arrived, without asking: the folder is shared only
/// between the owner's own computers. What fails validation is still refused, and a version that
/// cannot be applied stays held for a later run.
pub fn settle(store: &mut Store, paths: &Paths, host: &str) -> Result<Status, String> {
    let mut status = reconcile(store, paths, host)?;
    // Applying one version can reveal the next; bounded so a failing one cannot spin.
    for _ in 0..4 {
        let offers = incoming(store)?;
        if offers.is_empty() {
            break;
        }
        for offer in &offers {
            // An offer replaced by an earlier one in this pass comes back in the next.
            let _ = decide(store, paths, host, offer, true);
        }
        status = reconcile(store, paths, host)?;
    }
    Ok(status)
}

/// The copy a conflict keeps starts with its original's settings (hooks, MCP, instructions, role),
/// which are filed under the selection's id, not with none. A file that cannot be read is left alone;
/// the other computer's version of it is in the metadata backups.
fn inherit_settings(directory: &Path, id: &str, copy: &str) -> Result<(), String> {
    for (name, field) in [
        ("environment.json", "presets"),
        ("environment-codex.json", "presets"),
        ("role-instructions.json", "presets"),
        ("project-instructions.json", "choices"),
    ] {
        let path = directory.join(name);
        let Some(bytes) = crate::native::store::read_bounded(&path, 2 * 1024 * 1024) else {
            continue;
        };
        let Ok(mut file) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        let Some(entries) = file[field].as_object_mut() else {
            continue;
        };
        let added: Vec<_> = entries
            .iter()
            .filter_map(|(entry, value)| {
                // `<id>` or `<id>:<project>`.
                let rest = entry.strip_prefix(id)?;
                (rest.is_empty() || rest.starts_with(':'))
                    .then(|| (format!("{copy}{rest}"), value.clone()))
            })
            .collect();
        // Past its cap a reader refuses the whole file: the copy goes without rather than break it.
        let cap = if field == "choices" {
            super::project_instructions::MAX_CHOICES
        } else {
            super::environment::MAX_PRESETS
        };
        if added.is_empty() || entries.len() + added.len() > cap {
            continue;
        }
        entries.extend(added);
        let bytes = serde_json::to_vec(&file).map_err(|e| e.to_string())?;
        crate::native::store::write_atomic(&path, &bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Ends each conflict: the chosen head stays, every other head is kept (as an older revision of a
/// capability, as a copy of a preset or selection), and a merge record makes one head again.
#[allow(clippy::too_many_arguments)]
fn resolve_conflicts(
    store: &Store,
    paths: &Paths,
    journal: &Dir,
    host: &str,
    local: &mut Local,
    records: &[Record],
    views: &BTreeMap<String, View>,
    held: &BTreeSet<String>,
) -> Result<u64, String> {
    let mut wrote = 0;
    let objects: BTreeSet<&String> = records.iter().map(|r| &r.object).collect();
    for (key, view) in views {
        if !view.complete || !view.conflict {
            continue;
        }
        let chosen = &records[view.chosen];
        // A merge is published as this computer's: it may carry only what the owner accepted,
        // made here, or already holds.
        let here = local.objects.get(key).map(|s| s.content.clone());
        let mut refused_heads = BTreeSet::new();
        let mut waiting = held.contains(key);
        let mut accepted_heads = BTreeSet::new();
        for head in view.heads.iter().map(|&i| &records[i]) {
            if local.is_mine(head) || here.as_deref() == Some(&content_of(&head.body)) {
                continue;
            }
            match decision(store, &head.decision_key())? {
                Some(true) => {
                    accepted_heads.insert(head.id());
                }
                Some(false) => {
                    refused_heads.insert(head.id());
                }
                None => waiting = true,
            }
        }
        if refused_heads.contains(&chosen.id())
            || (waiting && here.as_deref() != Some(content_of(&chosen.body).as_str()))
        {
            continue;
        }
        let others: Vec<&Record> = view
            .heads
            .iter()
            .map(|&i| &records[i])
            .filter(|r| r.id() != chosen.id())
            .collect();
        if others.len() > MAX_MERGED {
            return Err("too many concurrent heads; reconcile a smaller peer batch first".into());
        }
        for loser in &others {
            if content_of(&loser.body) == content_of(&chosen.body)
                || loser.body == Body::Deleted
                || refused_heads.contains(&loser.id())
                || (waiting && !accepted_heads.contains(&loser.id()))
            {
                continue;
            }
            let copy = match &loser.body {
                Body::Preset(preset) => Some(Body::Preset(PresetBody {
                    name: conflict_name(&preset.name, &loser.host),
                    ..preset.clone()
                })),
                Body::Selection(selection) => Some(Body::Selection(SelectionBody {
                    name: conflict_name(&selection.name, &loser.host),
                    ..selection.clone()
                })),
                _ => None,
            };
            let kept = if let Some(copy) = copy {
                let kind = kind_of(key);
                let copy_key =
                    format!("{kind}/{}", derived_uuid(&format!("{key}\0{}", loser.id())));
                if !objects.contains(&copy_key) {
                    publish(
                        paths,
                        journal,
                        host,
                        local,
                        &copy_key,
                        None,
                        Vec::new(),
                        copy,
                    )?;
                    wrote += 1;
                    if let (Some(directory), Some(id), Some(copy_id)) = (
                        &paths.metadata,
                        key.strip_prefix("selection/"),
                        copy_key.strip_prefix("selection/"),
                    ) {
                        inherit_settings(directory, id, copy_id)?;
                    }
                } else if waiting {
                    continue;
                }
                format!(
                    "the version from {} is kept as a copy named \"{}\"",
                    loser.host,
                    conflict_name(&object_name(loser), &loser.host)
                )
            } else {
                format!(
                    "the version from {} is kept as an older revision",
                    loser.host
                )
            };
            push_note(
                &mut local.conflicts,
                note(
                    kind_of(key),
                    &object_name(chosen),
                    &format!(
                        "changed on two computers; {} shows the version from {}, {kept}",
                        "this library", chosen.host
                    ),
                ),
            );
        }
        if waiting {
            continue;
        }
        let merged: Vec<String> = others.iter().map(|r| r.id()).collect();
        publish(
            paths,
            journal,
            host,
            local,
            key,
            Some(chosen.id()),
            merged,
            chosen.body.clone(),
        )?;
        wrote += 1;
    }
    Ok(wrote)
}

/// The newest received version whose content the library already holds: for an object with no
/// bookkeeping here, any version; otherwise only a causal successor of the version the bookkeeping
/// names. A run that committed an application and then failed or was stopped before saving its
/// bookkeeping left exactly that; without it, the next run would publish the received content back
/// as a local edit and, once the sender moved on, report a false conflict. Content equal to an older
/// version stays an owner's edit (a revert), never adopted.
fn received(
    records: &[Record],
    view: Option<&View>,
    content: &str,
    after: Option<&Synced>,
) -> Option<Synced> {
    let view = view?;
    let eligible: Option<BTreeSet<String>> = match after {
        None => None,
        Some(synced) => Some(successors(records, view, synced.record.as_deref()?)),
    };
    let ok = |r: &Record| {
        content_of(&r.body) == content && eligible.as_ref().is_none_or(|ids| ids.contains(&r.id()))
    };
    let chosen = &records[view.chosen];
    let record = if ok(chosen) {
        chosen
    } else {
        view.all
            .iter()
            .rev()
            .map(|&i| &records[i])
            .find(|r| ok(r))?
    };
    Some(Synced {
        record: Some(record.id()),
        content: content.to_owned(),
    })
}

/// Every record of the object that descends from `base` through base or merge references.
fn successors(records: &[Record], view: &View, base: &str) -> BTreeSet<String> {
    let mut children: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for record in view.all.iter().map(|&i| &records[i]) {
        for parent in record.base.iter().chain(&record.merged) {
            children
                .entry(parent.as_str())
                .or_default()
                .push(record.id());
        }
    }
    let mut found = BTreeSet::new();
    let mut next = vec![base.to_owned()];
    while let Some(id) = next.pop() {
        for child in children.get(id.as_str()).into_iter().flatten() {
            if found.insert(child.clone()) {
                next.push(child.clone());
            }
        }
    }
    found
}

/// Supersede only heads whose content the local owner actually observed.
fn equivalent_heads(
    records: &[Record],
    view: Option<&View>,
    observed: &str,
    base: Option<&str>,
) -> Result<Vec<String>, String> {
    let merged: Vec<String> = view
        .into_iter()
        .flat_map(|v| &v.heads)
        .map(|&i| &records[i])
        .filter(|r| content_of(&r.body) == observed)
        .map(Record::id)
        .filter(|id| Some(id.as_str()) != base)
        .collect();
    if merged.len() > MAX_MERGED {
        return Err(
            "too many equivalent heads; reconcile a smaller peer batch before editing".into(),
        );
    }
    Ok(merged)
}

// ---------------------------------------------------------------------------------------------
// Materializing: every computer derives the same objects from the same records

#[derive(Debug, Clone)]
struct View {
    chosen: usize,
    heads: Vec<usize>,
    conflict: bool,
    /// All parents belong to this object and its graph is acyclic.
    complete: bool,
    /// Every record of the object, oldest first by rank.
    all: Vec<usize>,
}

fn rank(record: &Record) -> (bool, i64, &str, u64) {
    (
        !matches!(record.body, Body::Deleted | Body::Metadata(None)),
        record.at,
        record.device.as_str(),
        record.seq,
    )
}

/// Canonical logical versions within one object. Each DAG edge is visited once; cycles and
/// nodes depending on cycles retain their physical identities. Missing parents remain raw IDs.
/// Hashing the sorted semantic parents makes duplicate merges equivalent transitively, without
/// expanding ancestry or recursing through attacker-controlled history.
fn semantic_versions(records: &[Record], indices: &[usize]) -> (BTreeMap<String, String>, bool) {
    let by_id: BTreeMap<String, usize> = indices.iter().map(|&i| (records[i].id(), i)).collect();
    let mut parents = BTreeMap::new();
    let mut children: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut remaining = BTreeMap::new();
    let mut ready = BTreeSet::new();
    let mut complete = true;
    for &i in indices {
        let record = &records[i];
        let ids: BTreeSet<String> = record.base.iter().chain(&record.merged).cloned().collect();
        let mut count = 0;
        for parent in &ids {
            if let Some(&parent_index) = by_id.get(parent) {
                children.entry(parent_index).or_default().push(i);
                count += 1;
            } else {
                complete = false;
            }
        }
        parents.insert(i, ids);
        remaining.insert(i, count);
        if count == 0 {
            ready.insert(i);
        }
    }
    let mut versions = BTreeMap::new();
    while let Some(i) = ready.pop_first() {
        let canonical_parents: BTreeSet<String> = parents[&i]
            .iter()
            .map(|id| {
                versions
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| format!("record:{id}"))
            })
            .collect();
        let key = serde_json::to_vec(&(content_of(&records[i].body), canonical_parents))
            .expect("a semantic version serializes");
        versions.insert(records[i].id(), format!("semantic:{}", store::digest(&key)));
        for child in children.get(&i).into_iter().flatten() {
            let count = remaining
                .get_mut(child)
                .expect("a child has a dependency count");
            *count -= 1;
            if *count == 0 {
                ready.insert(*child);
            }
        }
    }
    complete &= versions.len() == indices.len();
    for id in by_id.keys() {
        versions
            .entry(id.clone())
            .or_insert_with(|| format!("record:{id}"));
    }
    (versions, complete)
}

fn materialize(records: &[Record]) -> BTreeMap<String, View> {
    let mut by_object: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, record) in records.iter().enumerate() {
        by_object.entry(&record.object).or_default().push(index);
    }
    let mut views = BTreeMap::new();
    for (object, mut indices) in by_object {
        indices.sort_by(|&a, &b| rank(&records[a]).cmp(&rank(&records[b])));
        let (versions, complete) = semantic_versions(records, &indices);
        let superseded: BTreeSet<String> = indices
            .iter()
            .flat_map(|&i| {
                let r = &records[i];
                r.base.iter().cloned().chain(r.merged.iter().cloned())
            })
            .map(|id| {
                versions
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| format!("record:{id}"))
            })
            .collect();
        // Rank chooses the displayed member of a logical version, never whether a causal
        // successor replaces it. Keep every physical record in `all` for revision history.
        let mut representatives = BTreeMap::new();
        for &i in &indices {
            let version = &versions[&records[i].id()];
            if !superseded.contains(version) {
                representatives.insert(version, i);
            }
        }
        let mut heads: Vec<usize> = representatives.into_values().collect();
        heads.sort_by(|&a, &b| rank(&records[a]).cmp(&rank(&records[b])));
        if heads.is_empty() {
            // Only a cycle of references gets here; the newest record decides.
            heads.push(*indices.last().expect("an object has a record"));
        }
        let chosen = *heads
            .iter()
            .max_by(|&&a, &&b| rank(&records[a]).cmp(&rank(&records[b])))
            .expect("at least one head");
        let contents: BTreeSet<String> = heads
            .iter()
            .map(|&i| content_of(&records[i].body))
            .collect();
        views.insert(
            object.to_owned(),
            View {
                chosen,
                heads,
                conflict: contents.len() > 1,
                complete,
                all: indices,
            },
        );
    }
    views
}

// Shared bodies reconstructed from the local library, without reading the journal.
fn library_objects(
    store: &Store,
    capabilities: &[SyncCapability],
) -> Result<BTreeMap<String, Body>, String> {
    let ids = capabilities.iter().map(|c| (c.id.clone(), c)).collect();
    let mut objects: BTreeMap<String, Body> = BTreeMap::new();
    for preset in store.presets().map_err(store_text)? {
        if let Some(items) = shared_items(&preset.items, &ids) {
            objects.insert(
                format!("preset/{}", preset.id),
                Body::Preset(PresetBody {
                    name: preset.name,
                    description: preset.description,
                    items,
                }),
            );
        }
    }
    for selection in store.selections().map_err(store_text)? {
        if let Some(items) = shared_items(&selection.items, &ids) {
            objects.insert(
                format!("selection/{}", selection.id),
                Body::Selection(SelectionBody {
                    name: selection.name,
                    provider: selection.provider,
                    items,
                    composites: selection.composites,
                }),
            );
        }
    }
    Ok(objects)
}

fn migrate_diary(
    store: &Store,
    local: &Local,
    records: &[Record],
) -> Result<BTreeMap<String, String>, String> {
    let capabilities = store.sync_capabilities().map_err(store_text)?;
    let objects = library_objects(store, &capabilities)?;
    let by_identity: BTreeMap<_, _> = capabilities
        .iter()
        .map(|capability| (capability.identity.as_str(), capability))
        .collect();
    let mut diary = BTreeMap::new();
    for record in records.iter().filter(|record| record.device == local.device) {
        let Some(synced) = local.objects.get(&record.object) else {
            continue;
        };
        let id = record.id();
        if synced.record.as_deref() != Some(id.as_str())
            || synced.content != content_of(&record.body)
        {
            continue;
        }
        let exists_here = match &record.body {
            Body::Capability(body) => record
                .object
                .strip_prefix("capability/")
                .and_then(|identity| by_identity.get(identity))
                .is_some_and(|capability| {
                    capability.revisions.iter().any(|revision| revision.tree_hash == body.tree_hash)
                }),
            _ => objects.get(&record.object) == Some(&record.body),
        };
        if exists_here {
            diary.insert(id, record.digest());
        }
    }
    Ok(diary)
}

/// What an object holds, for comparing versions. A capability is its content's digest.
fn content_of(body: &Body) -> String {
    match body {
        Body::Capability(capability) => format!("tree:{}", capability.tree_hash),
        Body::Deleted => DELETED.to_owned(),
        other => store::digest(&serde_json::to_vec(other).expect("a body serializes")),
    }
}

// ---------------------------------------------------------------------------------------------
// Applying a capability

#[derive(Debug)]
enum Applying {
    /// Something it needs has not arrived yet; the next run tries again.
    Wait(&'static str),
    /// Its content may not be stored here.
    Refuse(String),
    Fail(String),
}

/// Stores missing revisions, oldest first, and makes the chosen one current when available.
#[cfg(test)]
fn apply_capability(
    store: &mut Store,
    paths: &Paths,
    records: &[Record],
    view: &View,
    budget: u64,
) -> Result<String, Applying> {
    apply_capability_records(
        store,
        paths,
        records,
        view,
        &BTreeSet::new(),
        &mut BlobReads::new(budget),
        &mut BTreeMap::new(),
        &mut 0,
    )
}

/// `excluded` are records the owner has not accepted: neither stored nor made current.
#[allow(clippy::too_many_arguments)]
fn apply_capability_records(
    store: &mut Store,
    paths: &Paths,
    records: &[Record],
    view: &View,
    excluded: &BTreeSet<String>,
    blob_reads: &mut BlobReads,
    refused: &mut BTreeMap<String, String>,
    generation: &mut u64,
) -> Result<String, Applying> {
    let chosen = &records[view.chosen];
    let identity = &chosen.object["capability/".len()..];
    let mut order: Vec<&Record> = view
        .all
        .iter()
        .map(|&i| &records[i])
        .filter(|r| matches!(r.body, Body::Capability(_)) && r.id() != chosen.id())
        .collect();
    order.push(chosen);
    let mut waiting = None;
    let mut chosen_refused = None;
    for record in order {
        let is_chosen = record.id() == chosen.id();
        if excluded.contains(&record.id()) {
            continue;
        }
        if let Some(why) = refused.get(&record.id()) {
            if is_chosen {
                chosen_refused = Some(why.clone());
            }
            continue;
        }
        let Body::Capability(body) = &record.body else {
            return Err(Applying::Refuse("not a capability".into()));
        };
        // Held trees have already passed the import boundary. Neither read their blobs
        // again nor charge them against this run's budget.
        let current = store
            .current(identity)
            .map_err(|e| Applying::Fail(store_text(e)))?;
        if let Some(current) = &current
            && let Some(number) = store
                .tree_revision(&current.id, &body.tree_hash)
                .map_err(|e| Applying::Fail(store_text(e)))?
        {
            if is_chosen && current.revision != number {
                store
                    .restore(&current.id, number)
                    .map_err(|e| Applying::Fail(store_text(e)))?;
                *generation += 1;
            }
            continue;
        }
        let blobs = match Dir::open(paths, &["v1", "blobs"], false) {
            Ok(Some(blobs)) => blobs,
            Ok(None) => {
                waiting = Some("file contents not received yet");
                continue;
            }
            Err(why) => return Err(Applying::Fail(why)),
        };
        // A missing old blob must not consume the allowance needed by the current
        // revision, forever. Check availability without allocating any blob contents.
        let result = capability_ready(paths, &blobs, body, blob_reads).and_then(|()| {
            let size: u64 = body.files.iter().map(|f| f.size).sum();
            if size > blob_reads.remaining {
                return Err(Applying::Wait(MORE_NEXT_RUN));
            }
            blob_reads.remaining -= size;
            let new = assemble(paths, &blobs, identity, body, blob_reads)?;
            match store.import_revision(&new, is_chosen) {
                Ok(imported) => {
                    if imported.outcome != store::Outcome::Unchanged {
                        *generation += 1;
                    }
                    Ok(())
                }
                Err(StoreError::Invalid) => Err(Applying::Refuse("invalid capability".into())),
                Err(StoreError::Busy) => Err(Applying::Wait("library busy")),
                Err(error) => Err(Applying::Fail(store_text(error))),
            }
        });
        match result {
            Ok(()) => {}
            Err(Applying::Wait(why)) => {
                waiting = Some(why);
            }
            Err(Applying::Refuse(why)) => {
                refused.insert(record.id(), why.clone());
                if is_chosen {
                    chosen_refused = Some(why);
                }
            }
            Err(error) => return Err(error),
        }
    }
    if let Some(why) = chosen_refused {
        return Err(Applying::Refuse(why));
    }
    if let Some(why) = waiting {
        return Err(Applying::Wait(why));
    }
    let Body::Capability(body) = &chosen.body else {
        unreachable!()
    };
    Ok(body.tree_hash.clone())
}

struct BlobReads {
    remaining: u64,
    // A wrong declaration can be repeated by many records in any round of this run.
    checked_size_mismatches: BTreeSet<String>,
}

impl BlobReads {
    fn new(remaining: u64) -> Self {
        Self {
            remaining,
            checked_size_mismatches: BTreeSet::new(),
        }
    }
}

fn capability_ready(
    paths: &Paths,
    blobs: &Dir,
    body: &CapabilityBody,
    blob_reads: &mut BlobReads,
) -> Result<(), Applying> {
    for reference in &body.files {
        let file = blobs
            .file(&reference.sha256)
            .map_err(Applying::Refuse)?
            .ok_or(Applying::Wait("file contents not received yet"))?;
        let meta = file
            .metadata()
            .map_err(|e| Applying::Refuse(format!("blob: {e}")))?;
        if meta.len() != reference.size {
            quarantine_size_mismatch(
                paths,
                blobs,
                &reference.sha256,
                file,
                meta.len(),
                blob_reads,
            )?;
            return Err(Applying::Wait("file contents not received yet"));
        }
    }
    Ok(())
}

/// The capability a record describes, with its files read back from the shared blobs and every
/// file checked as an import from disk would check it.
fn assemble(
    paths: &Paths,
    blobs: &Dir,
    identity: &str,
    body: &CapabilityBody,
    blob_reads: &mut BlobReads,
) -> Result<NewCapability, Applying> {
    let mut files = Vec::with_capacity(body.files.len());
    let mut total = 0_u64;
    for file in &body.files {
        let bytes = read_blob(paths, blobs, &file.sha256, file.size, blob_reads)?
            .ok_or(Applying::Wait("file contents not received yet"))?;
        if let Some(reason) = unsafe_file(&file.path, &bytes) {
            return Err(Applying::Refuse(format!("{} ({reason})", file.path)));
        }
        total += file.size;
        files.push((file.path.clone(), bytes));
    }
    if total > MAX_TREE_BYTES as u64 || store::tree_digest(&files) != body.tree_hash {
        return Err(Applying::Refuse("content does not match its digest".into()));
    }
    Ok(NewCapability {
        identity: identity.to_owned(),
        provider: body.provider.clone(),
        source: body.source.clone(),
        kind: body.kind.clone(),
        name: body.name.clone(),
        description: body.description.clone(),
        origin: body.origin.clone(),
        files,
    })
}

/// A blob's bytes, or `None` while it is not here whole. One whose bytes are not its name is
/// moved aside into this computer's quarantine and waited for again: a damaged or planted copy
/// says nothing about the record that names it, and the synchronizer can still deliver the
/// right one.
fn read_blob(
    paths: &Paths,
    blobs: &Dir,
    hash: &str,
    size: u64,
    blob_reads: &mut BlobReads,
) -> Result<Option<Vec<u8>>, Applying> {
    if !hex64(hash) {
        return Err(Applying::Refuse("a shared file has a bad name".into()));
    }
    let Some(file) = blobs
        .file(hash)
        .map_err(|e| Applying::Refuse(format!("blob: {e}")))?
    else {
        return Ok(None);
    };
    let meta = file
        .metadata()
        .map_err(|e| Applying::Refuse(format!("blob: {e}")))?;
    if meta.len() != size {
        quarantine_size_mismatch(paths, blobs, hash, file, meta.len(), blob_reads)?;
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(size + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Applying::Refuse(format!("blob: {e}")))?;
    if store::digest(&bytes) != hash {
        quarantine(paths, blobs, hash);
        return Ok(None);
    }
    Ok((bytes.len() as u64 == size).then_some(bytes))
}

/// A record can lie about size. Only a failed digest check makes the blob itself bad.
fn quarantine_size_mismatch(
    paths: &Paths,
    blobs: &Dir,
    hash: &str,
    file: File,
    size: u64,
    blob_reads: &mut BlobReads,
) -> Result<(), Applying> {
    use sha2::{Digest, Sha256};
    if blob_reads.checked_size_mismatches.contains(hash) || size > MAX_FILE_BYTES as u64 {
        return Ok(());
    }
    if size > blob_reads.remaining {
        return Err(Applying::Wait(MORE_NEXT_RUN));
    }
    blob_reads.checked_size_mismatches.insert(hash.to_owned());
    #[cfg(test)]
    tests::SIZE_MISMATCH_HASHES.set(tests::SIZE_MISMATCH_HASHES.get() + 1);
    let mut digest = Sha256::new();
    let mut reader = (&file).take(size);
    let result = std::io::copy(&mut reader, &mut digest);
    blob_reads.remaining -= size - reader.limit();
    let bytes = result.map_err(|e| Applying::Refuse(format!("blob: {e}")))?;
    // If the file changed size, the bounded read may not hold its complete contents.
    if bytes == size
        && file.metadata().is_ok_and(|meta| meta.len() == size)
        && format!("{:x}", digest.finalize()) != hash
    {
        quarantine(paths, blobs, hash);
    }
    Ok(())
}

/// Moves a blob whose content is not its name out of the shared folder, into this computer's
/// own `quarantine`, both folders as opened: a link planted in either cannot redirect it. Across
/// file systems it is copied and then removed. A full quarantine (`MAX_QUARANTINE` files or
/// `MAX_QUARANTINE_BYTES`) keeps nothing more; the blob is only removed. Should every step fail
/// the blob stays, and is read and set aside again by a later run.
fn quarantine(paths: &Paths, blobs: &Dir, hash: &str) {
    if !hex64(hash) {
        return;
    }
    let Ok(dir) = Dir::private(&paths.local.join("quarantine")) else {
        return;
    };
    let size = blobs
        .file(hash)
        .ok()
        .flatten()
        .and_then(|f| f.metadata().ok())
        .map_or(0, |m| m.len());
    let room = quarantine_room(&dir, hash).is_some_and(|free| size <= free);
    if room {
        // One copy per name: a later bad copy replaces the earlier one.
        match nix::fcntl::renameat2(
            Some(blobs.file.as_raw_fd()),
            Path::new(hash),
            Some(dir.file.as_raw_fd()),
            Path::new(hash),
            nix::fcntl::RenameFlags::empty(),
        ) {
            Ok(()) => return,
            Err(nix::errno::Errno::EXDEV) => {
                let _ = copy_aside(blobs, &dir, hash, size);
            }
            Err(_) => {}
        }
    }
    let _ = nix::unistd::unlinkat(
        Some(blobs.file.as_raw_fd()),
        Path::new(hash),
        nix::unistd::UnlinkatFlags::NoRemoveDir,
    );
}

/// Bytes the quarantine can still take, or `None` when it holds as many files as it keeps.
/// A copy that replaces one of the same name does not count that one.
fn quarantine_room(dir: &Dir, hash: &str) -> Option<u64> {
    let names = dir.names(MAX_QUARANTINE + 1).ok()?;
    let mut used = 0_u64;
    let mut count = 0_usize;
    for name in names.iter().filter(|name| name.as_str() != hash) {
        count += 1;
        used += fs::symlink_metadata(dir.at(name)).map_or(0, |m| m.len());
    }
    (count < MAX_QUARANTINE).then(|| MAX_QUARANTINE_BYTES.saturating_sub(used))
}

/// Copies a blob into the quarantine under a fresh name, renamed into place once whole.
fn copy_aside(blobs: &Dir, dir: &Dir, hash: &str, size: u64) -> Result<(), String> {
    let mut source = blobs.file(hash)?.ok_or("gone")?;
    let temp = format!(".{}.tmp", uuid::Uuid::new_v4().simple());
    let mut target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_CLOEXEC)
        .open(dir.at(&temp))
        .map_err(|e| e.to_string())?;
    let copied = std::io::copy(&mut (&mut source).take(size), &mut target)
        .map_err(|e| e.to_string())
        .and_then(|_| target.sync_all().map_err(|e| e.to_string()))
        .and_then(|()| {
            nix::fcntl::renameat2(
                Some(dir.file.as_raw_fd()),
                Path::new(&temp),
                Some(dir.file.as_raw_fd()),
                Path::new(hash),
                nix::fcntl::RenameFlags::empty(),
            )
            .map_err(|e| e.to_string())
        });
    if copied.is_err() {
        let _ = fs::remove_file(dir.at(&temp));
    }
    copied
}

// ---------------------------------------------------------------------------------------------
// Publishing

fn publish_history(
    store: &Store,
    paths: &Paths,
    journal: &Dir,
    host: &str,
    local: &mut Local,
    key: &str,
    capability: &SyncCapability,
) -> Result<String, String> {
    // Older revisions first, the current one last, so that the current one is the head.
    let mut order: Vec<&store::SyncRevision> = capability
        .revisions
        .iter()
        .filter(|r| r.number != capability.current)
        .collect();
    order.push(revision_of(capability, capability.current));
    let mut base = None;
    for revision in order {
        let id = publish_capability(
            store,
            paths,
            journal,
            host,
            local,
            key,
            capability,
            revision,
            base.clone(),
            Vec::new(),
        )?;
        base = Some(id);
    }
    Ok(base.expect("a capability has a revision"))
}

#[allow(clippy::too_many_arguments)]
fn publish_capability(
    store: &Store,
    paths: &Paths,
    journal: &Dir,
    host: &str,
    local: &mut Local,
    key: &str,
    capability: &SyncCapability,
    revision: &store::SyncRevision,
    base: Option<String>,
    merged: Vec<String>,
) -> Result<String, String> {
    let content = store
        .revision_content(&capability.id, revision.number)
        .map_err(store_text)?;
    let blobs = Dir::open(paths, &["v1", "blobs"], true)?.ok_or("folder: unavailable")?;
    let mut files = Vec::with_capacity(content.len());
    for (path, bytes) in &content {
        let hash = store::digest(bytes);
        write_blob(paths, &blobs, &hash, bytes)?;
        files.push(FileRef {
            path: path.clone(),
            sha256: hash,
            size: bytes.len() as u64,
        });
    }
    let body = Body::Capability(CapabilityBody {
        provider: capability.provider.clone(),
        source: capability.source.clone(),
        kind: capability.kind.clone(),
        name: capability.name.clone(),
        description: revision.description.clone(),
        origin: revision.origin.clone(),
        tree_hash: revision.tree_hash.clone(),
        files,
    });
    publish(paths, journal, host, local, key, base, merged, body)
}

/// Writes one record into this device's journal, whole or not at all.
#[allow(clippy::too_many_arguments)]
fn publish(
    paths: &Paths,
    journal: &Dir,
    host: &str,
    local: &mut Local,
    key: &str,
    base: Option<String>,
    merged: Vec<String>,
    body: Body,
) -> Result<String, String> {
    // A journal that already holds later records (bookkeeping restored from a backup) continues after them.
    let seq = local.next_seq.max(last_seq(journal)? + 1).max(1);
    let record = Record {
        schema: if matches!(body, Body::Metadata(_)) {
            METADATA_SCHEMA
        } else {
            SCHEMA
        }
        .to_owned(),
        device: local.device.clone(),
        host: host.to_owned(),
        seq,
        at: now(),
        object: key.to_owned(),
        base,
        merged,
        body,
    };
    let bytes = serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?;
    // The diary first: a record this computer wrote is never one it does not recognize. Should
    // the write fail, the entry names a version that is not there, and the sequence is reused.
    local
        .published
        .get_or_insert_default()
        .insert(record.id(), record.digest());
    save_local(paths, local)?;
    write_new(paths, journal, &record_name(seq), &bytes, false)?;
    local.next_seq = seq + 1;
    Ok(record.id())
}

fn write_blob(paths: &Paths, blobs: &Dir, hash: &str, bytes: &[u8]) -> Result<(), String> {
    if fs::symlink_metadata(blobs.at(hash)).is_ok() {
        return Ok(());
    }
    match write_new(paths, blobs, hash, bytes, false) {
        // Named by its content: one already there is the same file.
        Err(error) if error.contains("exists") => Ok(()),
        other => other,
    }
}

/// Writes a file in the private staging folder and renames it into `dir`, so the synchronizer
/// never sees part of it. The staging folder is on the same file system as the shared one. The
/// rename is relative to the folder as opened, so a link planted in the shared folder cannot
/// redirect it; a file already there is replaced only when `replace` says so.
fn write_new(
    paths: &Paths,
    dir: &Dir,
    name: &str,
    bytes: &[u8],
    replace: bool,
) -> Result<(), String> {
    let temp = paths
        .staging()
        .join(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_CLOEXEC)
            .open(&temp)
            .map_err(|e| format!("write: {e}"))?;
        file.write_all(bytes).map_err(|e| format!("write: {e}"))?;
        file.sync_all().map_err(|e| format!("write: {e}"))?;
    }
    let flags = if replace {
        nix::fcntl::RenameFlags::empty()
    } else {
        nix::fcntl::RenameFlags::RENAME_NOREPLACE
    };
    if let Err(error) = nix::fcntl::renameat2(
        None,
        temp.as_path(),
        Some(dir.file.as_raw_fd()),
        Path::new(name),
        flags,
    ) {
        let _ = fs::remove_file(&temp);
        return Err(match error {
            nix::errno::Errno::EEXIST => format!("publish: {name} exists"),
            other => format!("publish: {other}"),
        });
    }
    let _ = nix::port::fs::sync_dir(&dir.file);
    Ok(())
}

fn write_applied(
    paths: &Paths,
    journal: &Dir,
    host: &str,
    local: &Local,
    records: &[Record],
    deferred: &BTreeMap<String, Note>,
    held: &BTreeSet<String>,
) -> Result<(), String> {
    let mut seen: BTreeMap<String, u64> = BTreeMap::new();
    let mut by_device: BTreeMap<&str, BTreeMap<u64, &Record>> = BTreeMap::new();
    for record in records {
        by_device
            .entry(&record.device)
            .or_default()
            .insert(record.seq, record);
    }
    for (device, journal_records) in by_device {
        let mut prefix = 0_u64;
        for (seq, record) in journal_records {
            if seq != prefix + 1
                || deferred.contains_key(&record.object)
                || held.contains(&record.object)
                || local.refused.contains_key(&record.id())
            {
                break;
            }
            prefix = seq;
        }
        if prefix > 0 {
            seen.insert(device.to_owned(), prefix);
        }
    }
    let previous = read_applied(journal);
    if previous
        .as_ref()
        .is_some_and(|p| p.seen == seen && p.host == host)
    {
        return Ok(());
    }
    let applied = Applied {
        schema: SCHEMA.to_owned(),
        device: local.device.clone(),
        host: host.to_owned(),
        at: now(),
        seen,
    };
    let bytes = serde_json::to_vec_pretty(&applied).map_err(|e| e.to_string())?;
    write_new(paths, journal, "applied.json", &bytes, true)
}

/// A device's acknowledgments, if its folder holds a plain, small, well-formed `applied.json`.
fn read_applied(dir: &Dir) -> Option<Applied> {
    let file = dir.file("applied.json").ok()??;
    let mut bytes = Vec::new();
    file.take(64 * 1024 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 64 * 1024 {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

// ---------------------------------------------------------------------------------------------
// Reading the shared folder

/// Every valid record of every device, and the files that were refused with why. A shared folder
/// larger than this version reads is an error: nothing is applied from part of it.
type Shared = (Vec<Record>, Vec<(String, String)>);

/// Records already parsed in this run, by device, file name and what `fstat` says of the file:
/// a run reads the folder several times and parses each unchanged file once. Bytes are still
/// counted on every read, so the limits hold whatever is cached.
type Cache = BTreeMap<(String, String), (FileStamp, Result<Option<Record>, &'static str>)>;
type FileStamp = (u64, u64, i64, i64);

fn read_records(paths: &Paths) -> Result<Shared, String> {
    read_records_cached(paths, &mut Cache::new())
}

fn read_records_cached(paths: &Paths, cache: &mut Cache) -> Result<Shared, String> {
    read_channel_records(paths, cache, LIBRARY_DEVICES, SCHEMA)
}

fn read_channel_records(
    paths: &Paths,
    cache: &mut Cache,
    channel: &str,
    schema: &str,
) -> Result<Shared, String> {
    let mut records = Vec::new();
    let mut refused = Vec::new();
    let Some(devices) = Dir::open(paths, &["v1", channel], false)? else {
        return Ok((records, refused));
    };
    let mut names: Vec<String> = devices
        .names(MAX_DEVICE_ENTRIES)?
        .into_iter()
        .filter(|name| device_ok(name))
        .collect();
    names.sort();
    if names.len() > MAX_DEVICES {
        return Err("too many sync devices; remove obsolete peer folders before retrying".into());
    }
    let mut bytes = 0_u64;
    let mut candidates = 0_usize;
    for device in names {
        let dir = match devices.child(&device, false) {
            Ok(Some(dir)) => dir,
            Ok(None) => continue,
            Err(_) => {
                refused.push((
                    display(&paths.root().join(channel).join(&device)),
                    "not a plain folder".to_owned(),
                ));
                continue;
            }
        };
        let mut files: Vec<(u64, String)> = dir
            .names(MAX_DIR_ENTRIES)?
            .into_iter()
            .filter_map(|name| Some((parse_record_name(&name)?, name)))
            .collect();
        files.sort();
        candidates += files.len();
        if candidates > MAX_RECORDS {
            return Err("the shared folder holds more records than this version reads".into());
        }
        for (seq, name) in files {
            match read_record(&dir, &name, &device, seq, &mut bytes, cache, schema) {
                Ok(Some(record)) => records.push(record),
                // A newer format: left for a newer version of the application.
                Ok(None) => {}
                Err(why) => refused.push((
                    display(&paths.root().join(channel).join(&device).join(&name)),
                    why.to_owned(),
                )),
            }
            if bytes > MAX_RECORDS_BYTES {
                return Err("the shared folder holds more records than this version reads".into());
            }
        }
    }
    Ok((records, refused))
}

fn read_record(
    dir: &Dir,
    name: &str,
    device: &str,
    seq: u64,
    total: &mut u64,
    cache: &mut Cache,
    schema: &str,
) -> Result<Option<Record>, &'static str> {
    use nix::port::fs::MetadataExt;
    let file = dir
        .file(name)
        .map_err(|_| "not a record file")?
        .ok_or("unreadable")?;
    let meta = nix::port::fs::fmeta(&file).map_err(|_| "unreadable")?;
    let stamp = (meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec());
    let key = (device.to_owned(), name.to_owned());
    if let Some((seen, result)) = cache.get(&key)
        && *seen == stamp
    {
        *total += meta.len().min(MAX_RECORD_BYTES + 1);
        return result.clone();
    }
    let result = parse_record(file, device, seq, total, schema);
    cache.insert(key, (stamp, result.clone()));
    result
}

fn parse_record(
    file: File,
    device: &str,
    seq: u64,
    total: &mut u64,
    schema: &str,
) -> Result<Option<Record>, &'static str> {
    let mut bytes = Vec::new();
    file.take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "unreadable")?;
    *total += bytes.len() as u64;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err("not a record file");
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| "not JSON")?;
    if value.get("schema").and_then(|s| s.as_str()) != Some(schema) {
        return Ok(None);
    }
    let record: Record = serde_json::from_value(value).map_err(|_| "malformed record")?;
    check_record(&record, device, seq)?;
    Ok(Some(record))
}

/// Whether a record is well formed and honest about where it is: its device and sequence number
/// are its folder and file name, and its content is what its kind allows.
pub fn check_record(record: &Record, device: &str, seq: u64) -> Result<(), &'static str> {
    if record.device != device || record.seq != seq || seq == 0 {
        return Err("record does not match its place");
    }
    if record.host.is_empty()
        || record.host.chars().count() > 64
        || record.host.chars().any(char::is_control)
    {
        return Err("bad host");
    }
    if record.merged.len() > MAX_MERGED
        || record
            .base
            .iter()
            .chain(&record.merged)
            .any(|id| !record_id_ok(id))
    {
        return Err("bad reference");
    }
    let (kind, key) = record.object.split_once('/').ok_or("bad object")?;
    if record.schema == METADATA_SCHEMA {
        return metadata::check_record(key, kind, &record.body);
    }
    match (&record.body, kind) {
        (Body::Capability(body), "capability") => check_capability(key, body),
        (Body::Preset(body), "preset") if store::uuid_ok(key) => {
            text_ok(&body.name, 80, true)?;
            text_ok(&body.description, 500, false)?;
            items_ok(&body.items)
        }
        (Body::Selection(body), "selection") if store::uuid_ok(key) => {
            text_ok(&body.name, 80, true)?;
            if !matches!(body.provider.as_str(), "claude_code" | "codex")
                || body.composites.len() > 16
            {
                return Err("bad selection");
            }
            items_ok(&body.items)
        }
        (Body::Deleted, "preset" | "selection") if store::uuid_ok(key) => Ok(()),
        _ => Err("object and content disagree"),
    }
}

fn check_capability(identity: &str, body: &CapabilityBody) -> Result<(), &'static str> {
    if !identity_form(identity) || !hex64(&body.tree_hash) {
        return Err("bad identity");
    }
    if body.files.is_empty() || body.files.len() > MAX_FILES {
        return Err("bad file list");
    }
    let mut seen = BTreeSet::new();
    let mut total = 0_u64;
    let mut entries: Vec<(&str, &str)> = Vec::with_capacity(body.files.len());
    for file in &body.files {
        if !hex64(&file.sha256)
            || file.size > MAX_FILE_BYTES as u64
            || !seen.insert(file.path.as_str())
        {
            return Err("bad file");
        }
        if file.path.is_empty()
            || file.path.len() > 256
            || file.path.starts_with('/')
            || file.path.contains('\\')
            || (cfg!(windows) && file.path.contains(':'))
            || file
                .path
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err("bad path");
        }
        total = total.checked_add(file.size).ok_or("tree too large")?;
        if total > MAX_TREE_BYTES as u64 {
            return Err("tree too large");
        }
        entries.push((file.path.as_str(), file.sha256.as_str()));
    }
    if store::tree_of_digests(&mut entries) != body.tree_hash {
        return Err("content does not match its digest");
    }
    Ok(())
}

fn items_ok(items: &[SharedItem]) -> Result<(), &'static str> {
    if items.len() > 128 {
        return Err("too many items");
    }
    let mut seen = BTreeSet::new();
    for item in items {
        if !identity_form(&item.identity)
            || !seen.insert(item.identity.as_str())
            || item.tree_hash.as_deref().is_some_and(|hash| !hex64(hash))
        {
            return Err("bad item");
        }
    }
    Ok(())
}

fn text_ok(value: &str, max: usize, required: bool) -> Result<(), &'static str> {
    if (required && value.trim().is_empty())
        || value.chars().count() > max
        || value.chars().any(char::is_control)
    {
        return Err("bad text");
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Local items and shared items

fn shared_items(
    items: &[Item],
    ids: &BTreeMap<String, &SyncCapability>,
) -> Option<Vec<SharedItem>> {
    items
        .iter()
        .map(|item| {
            let capability = ids.get(&item.capability)?;
            let tree_hash = match item.revision {
                Some(number) => Some(
                    capability
                        .revisions
                        .iter()
                        .find(|r| r.number == number)?
                        .tree_hash
                        .clone(),
                ),
                None => None,
            };
            Some(SharedItem {
                identity: capability.identity.clone(),
                tree_hash,
            })
        })
        .collect()
}

/// The local items of shared ones, or `None` while a capability or pinned revision is not here yet.
fn local_items(
    store: &Store,
    items: &[SharedItem],
    identities: &BTreeMap<String, &SyncCapability>,
) -> Result<Option<Vec<Item>>, String> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(capability) = identities.get(&item.identity) else {
            return Ok(None);
        };
        let revision = match &item.tree_hash {
            Some(tree) => match store
                .tree_revision(&capability.id, tree)
                .map_err(store_text)?
            {
                Some(number) => Some(number),
                None => return Ok(None),
            },
            None => None,
        };
        out.push(Item {
            capability: capability.id.clone(),
            revision,
        });
    }
    Ok(Some(out))
}

fn body_items(body: &Body) -> &[SharedItem] {
    match body {
        Body::Preset(preset) => &preset.items,
        Body::Selection(selection) => &selection.items,
        _ => &[],
    }
}

// ---------------------------------------------------------------------------------------------
// Status

fn status(
    paths: &Paths,
    host: &str,
    local: &Local,
    records: &[Record],
    pending: Vec<Note>,
    channel: &str,
) -> Status {
    let mine = records
        .iter()
        .filter(|r| local.is_mine(r))
        .map(|r| r.seq)
        .max()
        .unwrap_or(0);
    let mut peers: BTreeMap<String, Peer> = BTreeMap::new();
    for record in records.iter().filter(|r| r.device != local.device) {
        let peer = peers.entry(record.device.clone()).or_insert(Peer {
            device: record.device.clone(),
            host: record.host.clone(),
            last_heard: None,
            applied_mine: 0,
            published_mine: mine,
        });
        peer.host = record.host.clone();
        peer.last_heard = peer.last_heard.max(Some(record.at));
    }
    let devices = Dir::open(paths, &["v1", channel], false).ok().flatten();
    let names = devices
        .as_ref()
        .and_then(|d| d.names(MAX_DEVICE_ENTRIES).ok())
        .unwrap_or_default();
    if let Some(devices) = &devices {
        for device in names {
            if device == local.device || !device_ok(&device) {
                continue;
            }
            let Some(dir) = devices.child(&device, false).ok().flatten() else {
                continue;
            };
            let applied = read_applied(&dir);
            let Some(applied) = applied.filter(|a| a.device == device) else {
                continue;
            };
            let peer = peers.entry(device.clone()).or_insert(Peer {
                device: device.clone(),
                host: clean_host(&applied.host),
                last_heard: None,
                applied_mine: 0,
                published_mine: mine,
            });
            peer.applied_mine = applied
                .seen
                .get(&local.device)
                .copied()
                .unwrap_or(0)
                .min(mine);
            peer.last_heard = peer.last_heard.max(Some(applied.at));
        }
    }
    Status {
        enabled: true,
        folder: display(&paths.shared),
        device: local.device.clone(),
        host: host.to_owned(),
        generation: local.generation,
        last_run: Some(now()),
        last_success: local.last_success,
        error: None,
        published: mine,
        pending,
        conflicts: local.conflicts.clone(),
        rejected: local.rejected.clone(),
        removed: local.removed.clone(),
        peers: peers.into_values().collect(),
    }
}

// ---------------------------------------------------------------------------------------------
// Small pieces

fn load_local(paths: &Paths) -> Result<Local, String> {
    // A bookkeeping file that is there but is a link, someone else's or too large is an error:
    // starting over would publish the whole library again under a new device.
    let path = paths.local.join("state.json");
    if fs::symlink_metadata(&path).is_ok()
        && crate::native::store::read_bounded(&path, MAX_STATE_BYTES).is_none()
    {
        return Err(
            "state: state.json is not a plain file of this user; repair or remove it".into(),
        );
    }
    if let Some(local) = load_local_existing(paths) {
        return Ok(local);
    }
    let local = Local {
        device: uuid::Uuid::new_v4().simple().to_string(),
        next_seq: 1,
        published: Some(BTreeMap::new()),
        ..Local::default()
    };
    save_local(paths, &local)?;
    Ok(local)
}

fn load_local_existing(paths: &Paths) -> Option<Local> {
    let bytes =
        crate::native::store::read_bounded(&paths.local.join("state.json"), MAX_STATE_BYTES)?;
    let local: Local = serde_json::from_slice(&bytes).ok()?;
    device_ok(&local.device).then_some(local)
}

fn save_local(paths: &Paths, local: &Local) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(local).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return Err("state: too large".into());
    }
    // A fresh, never-followed temporary name, renamed over the old file.
    crate::native::store::write_atomic(&paths.local.join("state.json"), &bytes)
        .map_err(|e| format!("state: {e}"))
}

fn note_rejected(local: &mut Local, files: &[(String, String)]) {
    for (path, why) in files {
        let key = format!("file:{path}");
        if local.refused.insert(key, why.clone()).is_none() {
            push_note(&mut local.rejected, note("record", path, why));
        }
    }
}

fn push_note(notes: &mut Vec<Note>, note: Note) {
    if notes
        .iter()
        .any(|n| n.kind == note.kind && n.name == note.name && n.detail == note.detail)
    {
        return;
    }
    notes.push(note);
    if notes.len() > MAX_NOTES {
        let extra = notes.len() - MAX_NOTES;
        notes.drain(..extra);
    }
}

fn note(kind: &str, name: &str, detail: &str) -> Note {
    Note {
        at: now(),
        kind: kind.to_owned(),
        name: name.to_owned(),
        detail: detail.to_owned(),
    }
}

fn object_name(record: &Record) -> String {
    match &record.body {
        Body::Metadata(_) => record.object["metadata/".len()..].to_owned(),
        Body::Deleted => record.object.clone(),
        body => body_name(body),
    }
}

fn body_name(body: &Body) -> String {
    match body {
        Body::Capability(c) => c.name.clone(),
        Body::Preset(p) => p.name.clone(),
        Body::Selection(s) => s.name.clone(),
        Body::Metadata(_) | Body::Deleted => String::new(),
    }
}

fn kind_of(key: &str) -> &str {
    key.split('/').next().unwrap_or("object")
}

fn conflict_name(name: &str, host: &str) -> String {
    let suffix = format!(" (conflict, {})", host.chars().take(20).collect::<String>());
    let keep = 80 - suffix.chars().count();
    format!("{}{suffix}", name.chars().take(keep).collect::<String>())
}

/// A UUID-shaped id derived from text, so every computer names a conflict copy the same way.
fn derived_uuid(text: &str) -> String {
    let hash = store::digest(text.as_bytes());
    format!(
        "{}-{}-{}-{}-{}",
        &hash[0..8],
        &hash[8..12],
        &hash[12..16],
        &hash[16..20],
        &hash[20..32]
    )
}

fn current_tree(capability: &SyncCapability) -> String {
    revision_of(capability, capability.current)
        .tree_hash
        .clone()
}

fn revision_of(capability: &SyncCapability, number: i64) -> &store::SyncRevision {
    capability
        .revisions
        .iter()
        .find(|r| r.number == number)
        .or_else(|| capability.revisions.last())
        .expect("a capability has a revision")
}

fn record_name(seq: u64) -> String {
    format!("r-{seq:010}.json")
}

fn parse_record_name(name: &str) -> Option<u64> {
    let digits = name.strip_prefix("r-")?.strip_suffix(".json")?;
    (digits.len() == 10 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse().ok())?
}

fn last_seq(dir: &Dir) -> Result<u64, String> {
    Ok(dir
        .names(MAX_DIR_ENTRIES)?
        .iter()
        .filter_map(|name| parse_record_name(name))
        .max()
        .unwrap_or(0))
}

fn device_ok(name: &str) -> bool {
    name.len() == 32
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn record_id_ok(id: &str) -> bool {
    id.split_once(':').is_some_and(|(device, seq)| {
        device_ok(device)
            && !seq.is_empty()
            && seq.len() <= 10
            && seq.bytes().all(|b| b.is_ascii_digit())
    })
}

fn hex64(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn identity_form(identity: &str) -> bool {
    let (hash, suffix) = identity
        .split_once('#')
        .map_or((identity, None), |(h, n)| (h, Some(n)));
    hex64(hash)
        && suffix
            .is_none_or(|n| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()))
}

fn clean_host(host: &str) -> String {
    let host: String = host.chars().filter(|c| !c.is_control()).take(64).collect();
    if host.trim().is_empty() {
        "this computer".into()
    } else {
        host
    }
}

/// A folder of the shared folder, opened without following a symbolic link at any level of it:
/// a link another computer plants there cannot redirect a read or a write. The folder that holds
/// the shared one (`~/.local/share`) is this computer's own and is resolved as usual.
struct Dir {
    file: File,
}

impl Dir {
    fn open(paths: &Paths, parts: &[&str], create: bool) -> Result<Option<Dir>, String> {
        let base = paths.shared.parent().ok_or("folder: bad path")?;
        let anchor = base.parent().ok_or("folder: bad path")?;
        let mut names = Vec::new();
        for part in [base, paths.shared.as_path()] {
            names.push(
                part.file_name()
                    .and_then(|n| n.to_str())
                    .ok_or("folder: bad path")?
                    .to_owned(),
            );
        }
        names.extend(parts.iter().map(|part| (*part).to_owned()));
        if create {
            make_dir(anchor).map_err(|e| format!("folder: {e}"))?;
        }
        let file = match open_flags(anchor, true, false) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !create => {
                return Ok(None);
            }
            Err(error) => return Err(format!("folder: {error}")),
        };
        let mut dir = Dir { file };
        for name in names {
            match dir.child(&name, create)? {
                Some(next) => dir = next,
                None => return Ok(None),
            }
        }
        Ok(Some(dir))
    }

    /// A name in this folder as the system can open it, through the folder's descriptor.
    /// A folder of this computer's own, created 0700 when missing, refused when it is a link,
    /// someone else's or open to others.
    fn private(path: &Path) -> Result<Dir, String> {
        make_dir(path).map_err(|e| format!("folder: {e}"))?;
        let file = open_flags(path, true, true).map_err(|e| format!("folder: {e}"))?;
        use nix::port::fs::MetadataExt;
        let meta = nix::port::fs::fmeta(&file).map_err(|e| format!("folder: {e}"))?;
        if meta.uid() != nix::unistd::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err("folder: not private".into());
        }
        Ok(Dir { file })
    }

    fn at(&self, name: &str) -> PathBuf {
        nix::port::fs::fd_path(&self.file).join(name)
    }

    fn child(&self, name: &str, create: bool) -> Result<Option<Dir>, String> {
        if !plain_name(name) {
            return Err("folder: bad name".into());
        }
        if create {
            match fs::DirBuilder::new().mode(0o700).create(self.at(name)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(format!("folder: {error}")),
            }
        }
        let file = match open_flags(&self.at(name), true, true) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !create => {
                return Ok(None);
            }
            Err(_) => return Err(format!("folder: {name} is not a plain folder")),
        };
        // Someone else's folder, or one others may write to, could be filled behind our back.
        use nix::port::fs::MetadataExt;
        let meta = nix::port::fs::fmeta(&file).map_err(|e| format!("folder: {e}"))?;
        if meta.uid() != nix::unistd::geteuid().as_raw() {
            return Err(format!("folder: {name} belongs to another user"));
        }
        if meta.mode() & nix::port::fs::STRANGERS_WRITE != 0 {
            return Err(format!(
                "folder: {name} can be written by other users (mode {:o}); make it 0700",
                meta.mode() & 0o777
            ));
        }
        Ok(Some(Dir { file }))
    }

    /// A plain file of this folder: never a link, a pipe or a device.
    fn file(&self, name: &str) -> Result<Option<File>, String> {
        if !plain_name(name) {
            return Err("bad name".into());
        }
        let file = match open_flags(&self.at(name), false, true) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("not a plain file".into()),
        };
        use nix::port::fs::MetadataExt;
        match nix::port::fs::fmeta(&file) {
            Ok(meta) if meta.is_file() && meta.uid() == nix::unistd::geteuid().as_raw() => {
                Ok(Some(file))
            }
            Ok(meta) if meta.is_file() => Err("belongs to another user".into()),
            _ => Err("not a plain file".into()),
        }
    }

    /// The names in this folder, at most `limit` of them; more is an error, counted while reading.
    fn names(&self, limit: usize) -> Result<Vec<String>, String> {
        let entries = fs::read_dir(self.at(".")).map_err(|e| format!("folder: {e}"))?;
        let mut names = Vec::new();
        for (count, entry) in entries.enumerate() {
            let entry = entry.map_err(|e| format!("folder: {e}"))?;
            if count >= limit {
                return Err("the shared folder holds more files than this version reads".into());
            }
            if let Ok(name) = entry.file_name().into_string() {
                names.push(name);
            }
        }
        Ok(names)
    }
}

fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
        // On Windows these two also leave the folder, or name a stream of another file.
        && !(cfg!(windows) && name.contains(['\\', ':']))
}

fn open_flags(path: &Path, directory: bool, no_follow: bool) -> std::io::Result<File> {
    use nix::libc;
    let mut flags = libc::O_CLOEXEC | libc::O_NONBLOCK;
    if directory {
        flags |= libc::O_DIRECTORY;
    }
    if no_follow {
        flags |= libc::O_NOFOLLOW;
    }
    OpenOptions::new().read(true).custom_flags(flags).open(path)
}

/// Keeps what another computer's deletion removes from this library, in this computer's own
/// folder, and says where.
fn keep_deleted(paths: &Paths, key: &str, body: &Body) -> Result<String, String> {
    let dir = paths.local.join("trash");
    make_dir(&dir).map_err(|e| format!("trash: {e}"))?;
    let name = format!(
        "{}-{}.json",
        key.replace('/', "-"),
        uuid::Uuid::new_v4().simple()
    );
    let bytes = serde_json::to_vec_pretty(body).map_err(|e| e.to_string())?;
    let path = dir.join(name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("trash: {e}"))?;
    file.write_all(&bytes).map_err(|e| format!("trash: {e}"))?;
    file.sync_all().map_err(|e| format!("trash: {e}"))?;
    Ok(display(&path))
}

fn make_dir(dir: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

fn display(path: &Path) -> String {
    let text = path.to_string_lossy().into_owned();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && text.starts_with(&home) => {
            format!("~{}", &text[home.len()..])
        }
        _ => text,
    }
}

fn store_text(error: StoreError) -> String {
    format!("library: {error:?}").to_lowercase()
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "sync_tests.rs"]
mod tests;
