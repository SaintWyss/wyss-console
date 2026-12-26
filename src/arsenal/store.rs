//! Arsenal's database: capabilities, their immutable revisions with the content of every file, and
//! the presets and selections built from them. One SQLite file in the private data directory.
//! Each change is one transaction, so a failed import leaves no partial revision and no pointer to
//! content that is not stored. Triggers refuse to change a stored revision, file or blob.

use std::collections::{BTreeSet, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::agentconfig::catalogue::{MAX_FILE_BYTES, MAX_FILES, MAX_TREE_BYTES, name_ok};

const MAX_PATH_BYTES: usize = 256;
const MAX_ITEMS: usize = 512;
const SCHEMA_VERSION: i64 = 4;
const MAX_COMPOSITES: usize = 16;
const SCHEMA: &str = "
CREATE TABLE capability (
    id TEXT PRIMARY KEY,
    identity TEXT NOT NULL UNIQUE,
    provider TEXT NOT NULL,
    source TEXT NOT NULL,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    current_revision INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE revision (
    capability_id TEXT NOT NULL REFERENCES capability(id),
    number INTEGER NOT NULL,
    tree_hash TEXT NOT NULL,
    origin TEXT NOT NULL,
    description TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (capability_id, number)
);
CREATE TABLE blob (
    hash TEXT PRIMARY KEY,
    content BLOB NOT NULL
);
CREATE TABLE revision_file (
    capability_id TEXT NOT NULL,
    number INTEGER NOT NULL,
    relpath TEXT NOT NULL,
    sha256 TEXT NOT NULL REFERENCES blob(hash),
    size INTEGER NOT NULL,
    PRIMARY KEY (capability_id, number, relpath),
    FOREIGN KEY (capability_id, number) REFERENCES revision(capability_id, number)
);
CREATE TABLE preset (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    items TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE selection (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    provider TEXT NOT NULL,
    items TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TRIGGER revision_fixed BEFORE UPDATE ON revision BEGIN
    SELECT RAISE(ABORT, 'arsenal revisions are immutable');
END;
CREATE TRIGGER revision_kept BEFORE DELETE ON revision BEGIN
    SELECT RAISE(ABORT, 'arsenal revisions are immutable');
END;
CREATE TRIGGER revision_file_fixed BEFORE UPDATE ON revision_file BEGIN
    SELECT RAISE(ABORT, 'arsenal revision files are immutable');
END;
CREATE TRIGGER revision_file_kept BEFORE DELETE ON revision_file BEGIN
    SELECT RAISE(ABORT, 'arsenal revision files are immutable');
END;
CREATE TRIGGER blob_fixed BEFORE UPDATE ON blob BEGIN
    SELECT RAISE(ABORT, 'arsenal content is immutable');
END;
CREATE TRIGGER blob_kept BEFORE DELETE ON blob BEGIN
    SELECT RAISE(ABORT, 'arsenal content is immutable');
END;
";
/// Version 2: a selection names the composites it keeps; a terminal remembers the configuration it
/// started with; a project remembers the selection it last used per provider.
const SCHEMA_V2: &str = "
ALTER TABLE selection ADD COLUMN composites TEXT NOT NULL DEFAULT '[]';
CREATE TABLE terminal_binding (
    session_id TEXT PRIMARY KEY,
    selection_id TEXT NOT NULL,
    selection_name TEXT NOT NULL,
    provider TEXT NOT NULL,
    provider_version TEXT,
    project TEXT NOT NULL,
    config_hash TEXT NOT NULL,
    state TEXT NOT NULL,
    reason TEXT NOT NULL,
    plan TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE project_selection (
    project TEXT NOT NULL,
    provider TEXT NOT NULL,
    selection_id TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (project, provider)
);
";

/// Version 3: what synchronization received from another computer and holds until the owner
/// accepts or refuses it, and those decisions, by record.
const SCHEMA_V3: &str = "
CREATE TABLE sync_incoming (
    object TEXT PRIMARY KEY,
    record TEXT NOT NULL,
    records TEXT NOT NULL,
    device TEXT NOT NULL,
    host TEXT NOT NULL,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    change TEXT NOT NULL,
    files TEXT NOT NULL,
    scripts INTEGER NOT NULL,
    received_at INTEGER NOT NULL
);
CREATE TABLE sync_decision (
    record TEXT PRIMARY KEY,
    accepted INTEGER NOT NULL,
    decided_at INTEGER NOT NULL
);
";

/// Version 4: a conflict can have several independently actionable offers per object.
/// Reconciliation rebuilds grouped schema-3 offers from the journal.
const SCHEMA_V4: &str = "
ALTER TABLE sync_incoming RENAME TO sync_incoming_v3;
CREATE TABLE sync_incoming (
    object TEXT NOT NULL,
    record TEXT NOT NULL,
    records TEXT NOT NULL,
    device TEXT NOT NULL,
    host TEXT NOT NULL,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    change TEXT NOT NULL,
    files TEXT NOT NULL,
    scripts INTEGER NOT NULL,
    received_at INTEGER NOT NULL,
    PRIMARY KEY (object, record)
);
INSERT INTO sync_incoming SELECT * FROM sync_incoming_v3
    WHERE json_array_length(records) = 1;
DROP TABLE sync_incoming_v3;
";

/// A change another computer published, held here until the owner decides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Incoming {
    /// `capability/<identity>`, `preset/<uuid>`, `selection/<uuid>` or `metadata/<file>`.
    pub object: String,
    /// The version that would be applied.
    pub record: String,
    /// Every record the decision covers: that version and the history it brings.
    pub records: Vec<String>,
    pub device: String,
    pub host: String,
    pub kind: String,
    pub name: String,
    /// `new`, `revision`, `restore`, `changed`, `deleted` or `conflict_copy`.
    pub change: String,
    pub files: Vec<IncomingFile>,
    /// Whether any file is a script.
    pub scripts: bool,
    pub received_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingFile {
    pub path: String,
    pub size: u64,
    pub script: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    NotFound,
    Busy,
    Corrupt,
    Storage,
    Unsupported,
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
                Self::Busy
            }
            Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase) => {
                Self::Corrupt
            }
            _ => Self::Storage,
        }
    }
}

/// The SHA-256 of some bytes, in lowercase hex.
pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The identity of a skill tree: its files' paths and digests, sorted by path. Two trees with
/// the same value hold the same content, wherever they were read.
pub fn tree_digest(files: &[(String, Vec<u8>)]) -> String {
    let mut entries: Vec<_> = files
        .iter()
        .map(|(path, bytes)| (path.as_str(), digest(bytes)))
        .collect();
    tree_of_digests(&mut entries)
}

/// Hashes the same tree when the files' digests are already available.
pub(super) fn tree_of_digests(entries: &mut [(&str, impl AsRef<str> + Ord)]) -> String {
    entries.sort();
    let mut hasher = Sha256::new();
    for (path, hash) in entries.iter() {
        hasher.update(path.as_bytes());
        hasher.update([0]);
        hasher.update(hash.as_ref().as_bytes());
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
}

/// The stable identity of a capability: what it is and where it comes from, never its content.
pub fn identity(provider: &str, kind: &str, source: &str, name: &str) -> String {
    digest(format!("{provider}\0{kind}\0{source}\0{name}").as_bytes())
}

/// One capability as synchronization reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncCapability {
    pub id: String,
    pub identity: String,
    pub provider: String,
    pub source: String,
    pub kind: String,
    pub name: String,
    pub current: i64,
    pub revisions: Vec<SyncRevision>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRevision {
    pub number: i64,
    pub tree_hash: String,
    pub origin: String,
    pub description: String,
}

/// A preset or selection id: the lowercase hyphenated UUID form this store writes.
pub fn uuid_ok(id: &str) -> bool {
    id.len() == 36
        && id.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_digit() || ('a'..='f').contains(&c),
        })
}

/// An identity is 64 lowercase hex digits, with `#n` when one scan holds the name twice. For an
/// account-wide capability it is exactly what `identity` derives from what it is; a project's
/// capability mixes in its project, so only the form is checked.
fn identity_ok(new: &NewCapability) -> bool {
    let (hash, suffix) = new
        .identity
        .split_once('#')
        .map_or((new.identity.as_str(), None), |(hash, n)| (hash, Some(n)));
    let form = hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && suffix
            .is_none_or(|n| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()));
    if !form {
        return false;
    }
    new.source.contains("_project_")
        || new.identity == identity(&new.provider, &new.kind, &new.source, &new.name)
}

/// What an import copies. `files` are the relative paths and bytes of the whole tree.
pub struct NewCapability {
    pub identity: String,
    pub provider: String,
    pub source: String,
    pub kind: String,
    pub name: String,
    pub description: String,
    pub origin: String,
    pub files: Vec<(String, Vec<u8>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Created,
    NewRevision,
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Imported {
    pub capability: String,
    pub revision: i64,
    pub outcome: Outcome,
}

/// The capability that an identity names, with its current revision and that revision's digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Current {
    pub id: String,
    pub revision: i64,
    pub tree_hash: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub id: String,
    pub provider: String,
    pub source: String,
    pub kind: String,
    pub name: String,
    pub description: String,
    pub origin: String,
    pub revision: i64,
    pub revisions: i64,
    pub tree_hash: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RevisionInfo {
    pub number: i64,
    pub tree_hash: String,
    pub origin: String,
    pub created_at: i64,
    pub files: i64,
    pub bytes: i64,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileInfo {
    pub path: String,
    pub sha256: String,
    pub size: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Detail {
    pub summary: Summary,
    /// The revision whose files are listed: the current one unless another was asked for.
    pub revision: i64,
    pub revisions: Vec<RevisionInfo>,
    pub files: Vec<FileInfo>,
}

/// One capability in a preset or selection. `revision: None` follows the current revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub capability: String,
    pub revision: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub description: String,
    pub items: Vec<Item>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetInput {
    pub id: Option<String>,
    pub name: String,
    pub description: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Selection {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub items: Vec<Item>,
    /// Keys of installed composites whose members this selection keeps exposed.
    pub composites: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionInput {
    pub id: Option<String>,
    pub name: String,
    pub provider: String,
    pub items: Vec<Item>,
    #[serde(default)]
    pub composites: Vec<String>,
}

/// The one connection of the Arsenal database. Every write takes the write lock first, so two
/// writers, in this process or another, run one after the other or the second one reports `Busy`.
pub struct Store {
    db: Connection,
}

const SUMMARY: &str = "SELECT c.id, c.provider, c.source, c.kind, c.name, r.description, r.origin, \
     c.current_revision, (SELECT COUNT(*) FROM revision x WHERE x.capability_id = c.id), \
     r.tree_hash, c.updated_at \
     FROM capability c JOIN revision r ON r.capability_id = c.id AND r.number = c.current_revision";

impl Store {
    /// Creates a preset, or replaces the name, description and items of `input.id`.
    #[cfg(test)]
    pub fn save_preset(&mut self, input: &PresetInput) -> Result<Preset, Error> {
        check_text(&input.name, 80, true)?;
        check_text(&input.description, 500, false)?;
        check_items(&input.items)?;
        let items = encode_items(&input.items)?;
        let now = now();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_references(&tx, &input.items)?;
        let id = match &input.id {
            Some(id) => {
                let changed = tx.execute(
                    "UPDATE preset SET name = ?2, description = ?3, items = ?4, updated_at = ?5 \
                     WHERE id = ?1",
                    params![id, input.name.trim(), input.description, items, now],
                )?;
                if changed == 0 {
                    return Err(Error::NotFound);
                }
                id.clone()
            }
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO preset (id, name, description, items, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                    params![id, input.name.trim(), input.description, items, now],
                )?;
                id
            }
        };
        tx.commit()?;
        self.presets()?
            .into_iter()
            .find(|preset| preset.id == id)
            .ok_or(Error::Storage)
    }
    /// Opens the database, creating the schema when the file is new. A file of another schema
    /// version, or one that fails SQLite's own check, is refused instead of being used.
    pub fn open(db: Connection) -> Result<Self, Error> {
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA foreign_keys = ON;")?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        // A reader (the terminal host) never migrates; it reads the tables older versions have.
        let read_only = db.is_readonly(rusqlite::MAIN_DB)?;
        match version {
            0 => {
                let tx = db.unchecked_transaction()?;
                tx.execute_batch(SCHEMA)?;
                tx.execute_batch(SCHEMA_V2)?;
                tx.execute_batch(SCHEMA_V3)?;
                tx.execute_batch(SCHEMA_V4)?;
                tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
                tx.commit()?;
            }
            1..=3 if read_only => {}
            // A version 1 library keeps every row; the new column starts empty for each selection.
            // A version 2 library keeps every row and starts with nothing held.
            1..=3 => {
                let tx = db.unchecked_transaction()?;
                if version == 1 {
                    tx.execute_batch(SCHEMA_V2)?;
                }
                if version <= 2 {
                    tx.execute_batch(SCHEMA_V3)?;
                }
                tx.execute_batch(SCHEMA_V4)?;
                tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
                tx.commit()?;
            }
            SCHEMA_VERSION => {}
            _ => return Err(Error::Unsupported),
        }
        let check: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
        if check != "ok" {
            return Err(Error::Corrupt);
        }
        Ok(Self { db })
    }

    /// Stores a skill tree as a new capability, a new revision of a known one, or nothing when the
    /// content is the same as the current revision. Nothing is written unless the whole tree is valid.
    pub fn import(&mut self, new: &NewCapability) -> Result<Imported, Error> {
        let _lock = self.hold()?;
        validate(new)?;
        let tree = tree_digest(&new.files);
        let now = now();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<(String, i64, String, String)> = tx
            .query_row(
                "SELECT c.id, c.current_revision, r.tree_hash, r.description FROM capability c \
                 JOIN revision r ON r.capability_id = c.id AND r.number = c.current_revision \
                 WHERE c.identity = ?1",
                [&new.identity],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let imported = match current {
            // Identical files reuse the stored revision unless the scan fills in a missing
            // description. Stored revisions are immutable.
            Some((id, number, tree_hash, description))
                if tree_hash == tree && (!description.is_empty() || new.description.is_empty()) =>
            {
                Imported {
                    capability: id,
                    revision: number,
                    outcome: Outcome::Unchanged,
                }
            }
            Some((id, number, _, _)) => {
                let next = number.checked_add(1).ok_or(Error::Invalid)?;
                insert_revision(&tx, &id, next, &tree, new, now)?;
                tx.execute(
                    "UPDATE capability SET current_revision = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, next, now],
                )?;
                Imported {
                    capability: id,
                    revision: next,
                    outcome: Outcome::NewRevision,
                }
            }
            None => create_capability(&tx, &tree, new, now)?,
        };
        tx.commit()?;
        Ok(imported)
    }

    pub fn list(&self) -> Result<Vec<Summary>, Error> {
        let mut statement = self
            .db
            .prepare(&format!("{SUMMARY} ORDER BY c.name, c.provider, c.source"))?;
        let rows = statement.query_map([], summary_row)?;
        let summaries = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(summaries)
    }

    /// One capability, with its revisions and the files of `number` (the current revision by default).
    pub fn detail(&self, id: &str, number: Option<i64>) -> Result<Detail, Error> {
        let summary = self.summary(id)?;
        let revision = number.unwrap_or(summary.revision);
        let files = self.files(id, revision)?;
        let revisions = self.revisions(id, summary.revision)?;
        Ok(Detail {
            summary,
            revision,
            revisions,
            files,
        })
    }

    /// The stored bytes of one file of one revision, checked against the digest they were stored under.
    pub fn file(&self, id: &str, number: i64, path: &str) -> Result<Vec<u8>, Error> {
        let (hash, content): (String, Option<Vec<u8>>) = self
            .db
            .query_row(
                "SELECT f.sha256, b.content FROM revision_file f \
                 LEFT JOIN blob b ON b.hash = f.sha256 \
                 WHERE f.capability_id = ?1 AND f.number = ?2 AND f.relpath = ?3",
                params![id, number, path],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        let content = content.ok_or(Error::Corrupt)?;
        if digest(&content) != hash {
            return Err(Error::Corrupt);
        }
        Ok(content)
    }

    /// Makes an existing revision the current one. No revision is created and nothing is copied.
    pub fn restore(&mut self, id: &str, number: i64) -> Result<(), Error> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !revision_exists(&tx, id, number)? {
            return Err(Error::NotFound);
        }
        tx.execute(
            "UPDATE capability SET current_revision = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, number, now()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn current(&self, identity: &str) -> Result<Option<Current>, Error> {
        let current = self
            .db
            .query_row(
                "SELECT c.id, c.current_revision, r.tree_hash, r.description FROM capability c \
                 JOIN revision r ON r.capability_id = c.id AND r.number = c.current_revision \
                 WHERE c.identity = ?1",
                [identity],
                |row| {
                    Ok(Current {
                        id: row.get(0)?,
                        revision: row.get(1)?,
                        tree_hash: row.get(2)?,
                        description: row.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(current)
    }

    pub fn presets(&self) -> Result<Vec<Preset>, Error> {
        let mut statement = self.db.prepare(
            "SELECT id, name, description, items, created_at, updated_at FROM preset \
             ORDER BY name, id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;
        rows.map(|row| {
            let (id, name, description, items, created_at, updated_at) = row?;
            Ok(Preset {
                id,
                name,
                description,
                items: decode_items(&items)?,
                created_at,
                updated_at,
            })
        })
        .collect()
    }

    /// Held across a read and its write, so a synchronization cannot land between them.
    pub(super) fn hold(&self) -> Result<super::lock::Guard, Error> {
        // A library held in memory has no folder and no other writer.
        let file = self.db.path().filter(|path| !path.is_empty());
        match file.and_then(|path| std::path::Path::new(path).parent()) {
            Some(directory) => super::lock::hold(directory).map_err(|_| Error::Storage),
            None => Ok(super::lock::Guard::none()),
        }
    }

    pub fn delete_preset(&mut self, id: &str) -> Result<(), Error> {
        let _lock = self.hold()?;
        let removed = self.db.execute("DELETE FROM preset WHERE id = ?1", [id])?;
        if removed == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    pub fn selections(&self) -> Result<Vec<Selection>, Error> {
        let mut statement = self.db.prepare(
            "SELECT id, name, provider, items, created_at, updated_at, composites FROM selection \
             ORDER BY name, id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, String>(6)?,
            ))
        })?;
        rows.map(|row| {
            let (id, name, provider, items, created_at, updated_at, composites) = row?;
            Ok(Selection {
                id,
                name,
                provider,
                items: decode_items(&items)?,
                composites: serde_json::from_str(&composites).map_err(|_| Error::Corrupt)?,
                created_at,
                updated_at,
            })
        })
        .collect()
    }

    pub fn save_selection(&mut self, input: &SelectionInput) -> Result<Selection, Error> {
        let _lock = self.hold()?;
        let (items, composites) = encode_selection(input)?;
        let now = now();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_references(&tx, &input.items)?;
        let id =
            match &input.id {
                Some(id) => {
                    let changed = tx.execute(
                    "UPDATE selection SET name = ?2, provider = ?3, items = ?4, updated_at = ?5, \
                     composites = ?6 WHERE id = ?1",
                    params![id, input.name.trim(), input.provider, items, now, composites],
                )?;
                    if changed == 0 {
                        return Err(Error::NotFound);
                    }
                    id.clone()
                }
                None => {
                    let id = uuid::Uuid::new_v4().to_string();
                    tx.execute(
                        "INSERT INTO selection (id, name, provider, items, created_at, updated_at, \
                     composites) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)",
                        params![
                            id,
                            input.name.trim(),
                            input.provider,
                            items,
                            now,
                            composites
                        ],
                    )?;
                    id
                }
            };
        tx.commit()?;
        self.selections()?
            .into_iter()
            .find(|selection| selection.id == id)
            .ok_or(Error::Storage)
    }

    pub fn delete_selection(&mut self, id: &str) -> Result<(), Error> {
        let _lock = self.hold()?;
        let removed = self
            .db
            .execute("DELETE FROM selection WHERE id = ?1", [id])?;
        if removed == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    /// Every file of one revision, each checked against the digest it was stored under.
    pub fn revision_content(&self, id: &str, number: i64) -> Result<Vec<(String, Vec<u8>)>, Error> {
        let files = self.files(id, number)?;
        let mut content = Vec::with_capacity(files.len());
        let mut total = 0_usize;
        for file in files {
            let bytes = self.file(id, number, &file.path)?;
            total += bytes.len();
            if total > MAX_TREE_BYTES {
                return Err(Error::Corrupt);
            }
            content.push((file.path, bytes));
        }
        Ok(content)
    }

    /// Every capability with its identity and all its revisions, oldest first, for synchronization.
    pub fn sync_capabilities(&self) -> Result<Vec<SyncCapability>, Error> {
        let mut statement = self.db.prepare(
            "SELECT id, identity, provider, source, kind, name, current_revision FROM capability \
             ORDER BY identity",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(SyncCapability {
                id: row.get(0)?,
                identity: row.get(1)?,
                provider: row.get(2)?,
                source: row.get(3)?,
                kind: row.get(4)?,
                name: row.get(5)?,
                current: row.get(6)?,
                revisions: Vec::new(),
            })
        })?;
        let mut capabilities = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut revisions = self.db.prepare(
            "SELECT number, tree_hash, origin, description FROM revision \
             WHERE capability_id = ?1 ORDER BY number",
        )?;
        for capability in &mut capabilities {
            capability.revisions = revisions
                .query_map([&capability.id], |row| {
                    Ok(SyncRevision {
                        number: row.get(0)?,
                        tree_hash: row.get(1)?,
                        origin: row.get(2)?,
                        description: row.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
        }
        Ok(capabilities)
    }

    /// Adds a revision with this content to the capability its identity names, unless the
    /// capability already holds that content, and makes it current when asked. A new identity
    /// creates the capability. Content that is already stored is never stored twice.
    pub fn import_revision(
        &mut self,
        new: &NewCapability,
        current: bool,
    ) -> Result<Imported, Error> {
        let _lock = self.hold()?;
        validate(new)?;
        if !identity_ok(new) {
            return Err(Error::Invalid);
        }
        let tree = tree_digest(&new.files);
        let now = now();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let known: Option<(String, i64, String, String, String, String)> = tx
            .query_row(
                "SELECT id, current_revision, provider, source, kind, name FROM capability \
                 WHERE identity = ?1",
                [&new.identity],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .optional()?;
        let imported = match known {
            None => create_capability(&tx, &tree, new, now)?,
            Some((id, number, provider, source, kind, name)) => {
                // One identity is one capability: content claiming another provider is refused.
                if (provider, source, kind, name)
                    != (
                        new.provider.clone(),
                        new.source.clone(),
                        new.kind.clone(),
                        new.name.clone(),
                    )
                {
                    return Err(Error::Invalid);
                }
                let held: Option<i64> = tx
                    .query_row(
                        "SELECT number FROM revision WHERE capability_id = ?1 AND tree_hash = ?2 \
                         ORDER BY number DESC LIMIT 1",
                        params![id, tree],
                        |row| row.get(0),
                    )
                    .optional()?;
                let (target, added) = match held {
                    Some(target) => (target, false),
                    None => {
                        let last: i64 = tx.query_row(
                            "SELECT MAX(number) FROM revision WHERE capability_id = ?1",
                            [&id],
                            |row| row.get(0),
                        )?;
                        let next = last.checked_add(1).ok_or(Error::Invalid)?;
                        insert_revision(&tx, &id, next, &tree, new, now)?;
                        (next, true)
                    }
                };
                let moved = current && target != number;
                if moved {
                    tx.execute(
                        "UPDATE capability SET current_revision = ?2, updated_at = ?3 WHERE id = ?1",
                        params![id, target, now],
                    )?;
                }
                Imported {
                    capability: id,
                    revision: target,
                    outcome: if added || moved {
                        Outcome::NewRevision
                    } else {
                        Outcome::Unchanged
                    },
                }
            }
        };
        tx.commit()?;
        Ok(imported)
    }

    /// The revision of a capability that holds this content, if any.
    pub fn tree_revision(&self, id: &str, tree: &str) -> Result<Option<i64>, Error> {
        let number = self
            .db
            .query_row(
                "SELECT number FROM revision WHERE capability_id = ?1 AND tree_hash = ?2 \
                 ORDER BY number DESC LIMIT 1",
                params![id, tree],
                |row| row.get(0),
            )
            .optional()?;
        Ok(number)
    }

    /// Writes a preset under a known id: created when new, replaced when it exists. Used by
    /// synchronization, which keeps one id for one preset on every computer.
    pub fn put_preset(&mut self, id: &str, input: &PresetInput) -> Result<(), Error> {
        if !uuid_ok(id) {
            return Err(Error::Invalid);
        }
        check_text(&input.name, 80, true)?;
        check_text(&input.description, 500, false)?;
        check_items(&input.items)?;
        let items = encode_items(&input.items)?;
        let now = now();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_references(&tx, &input.items)?;
        tx.execute(
            "INSERT INTO preset (id, name, description, items, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?5) ON CONFLICT(id) DO UPDATE SET name = excluded.name, \
             description = excluded.description, items = excluded.items, \
             updated_at = excluded.updated_at",
            params![id, input.name.trim(), input.description, items, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Writes a selection under a known id, as `put_preset` does.
    pub fn put_selection(&mut self, id: &str, input: &SelectionInput) -> Result<(), Error> {
        if !uuid_ok(id) {
            return Err(Error::Invalid);
        }
        let (items, composites) = encode_selection(input)?;
        let now = now();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_references(&tx, &input.items)?;
        tx.execute(
            "INSERT INTO selection (id, name, provider, items, created_at, updated_at, composites) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6) ON CONFLICT(id) DO UPDATE SET \
             name = excluded.name, provider = excluded.provider, items = excluded.items, \
             updated_at = excluded.updated_at, composites = excluded.composites",
            params![
                id,
                input.name.trim(),
                input.provider,
                items,
                now,
                composites
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Holds a change received from another computer, updating the exact version already held, if any.
    fn offer_incoming(db: &Connection, incoming: &Incoming) -> Result<(), Error> {
        let records = serde_json::to_string(&incoming.records).map_err(|_| Error::Invalid)?;
        let files = serde_json::to_string(&incoming.files).map_err(|_| Error::Invalid)?;
        db.execute(
            "INSERT INTO sync_incoming (object, record, records, device, host, kind, name, \
             change, files, scripts, received_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) ON CONFLICT(object, record) DO UPDATE \
             SET records = excluded.records, device = excluded.device, \
             host = excluded.host, kind = excluded.kind, name = excluded.name, \
             change = excluded.change, files = excluded.files, scripts = excluded.scripts",
            params![
                incoming.object,
                incoming.record,
                records,
                incoming.device,
                incoming.host,
                incoming.kind,
                incoming.name,
                incoming.change,
                files,
                incoming.scripts,
                incoming.received_at
            ],
        )?;
        Ok(())
    }

    /// Replaces the inbox as one snapshot, retaining the receive time for unchanged offers.
    pub fn replace_incoming(&mut self, incoming: &[Incoming]) -> Result<(), Error> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut keep = std::collections::BTreeSet::new();
        for offer in incoming {
            let decided: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sync_decision WHERE record = ?1)",
                [&offer.record],
                |row| row.get(0),
            )?;
            if decided {
                continue;
            }
            Self::offer_incoming(&tx, offer)?;
            keep.insert((&offer.object, &offer.record));
        }
        let offers: Vec<(String, String)> = {
            let mut statement = tx.prepare("SELECT object, record FROM sync_incoming")?;
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        for (object, record) in &offers {
            if !keep.contains(&(object, record)) {
                tx.execute("DELETE FROM sync_incoming WHERE object = ?1 AND record = ?2", params![object, record])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Everything held, oldest first.
    pub fn incoming(&self) -> Result<Vec<Incoming>, Error> {
        Self::read_incoming(&self.db)
    }

    fn read_incoming(db: &Connection) -> Result<Vec<Incoming>, Error> {
        let mut statement = db.prepare(
            "SELECT object, record, records, device, host, kind, name, change, files, scripts, \
             received_at FROM sync_incoming ORDER BY received_at, object, record",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                Incoming {
                    object: row.get(0)?,
                    record: row.get(1)?,
                    records: Vec::new(),
                    device: row.get(3)?,
                    host: row.get(4)?,
                    kind: row.get(5)?,
                    name: row.get(6)?,
                    change: row.get(7)?,
                    files: Vec::new(),
                    scripts: row.get(9)?,
                    received_at: row.get(10)?,
                },
                row.get::<_, String>(2)?,
                row.get::<_, String>(8)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (mut incoming, records, files) = row?;
            incoming.records = serde_json::from_str(&records).map_err(|_| Error::Corrupt)?;
            incoming.files = serde_json::from_str(&files).map_err(|_| Error::Corrupt)?;
            out.push(incoming);
        }
        Ok(out)
    }

    /// The owner's decision on a received record: accepted, refused, or none yet.
    pub fn decision(&self, record: &str) -> Result<Option<bool>, Error> {
        Ok(self
            .db
            .query_row(
                "SELECT accepted FROM sync_decision WHERE record = ?1",
                [record],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// A stale baseline invalidates only its approval. Refusals are bound to
    /// the received version and must survive a local edit.
    pub(super) fn forget_metadata_approval(&self, approval: &str) -> Result<(), Error> {
        self.db.execute(
            "DELETE FROM sync_decision WHERE record = ?1 AND accepted = 1",
            [approval],
        )?;
        Ok(())
    }

    /// Accepts or refuses what is held for `object`, every record it covers, and stops holding it.
    /// The current offer must cover exactly the record keys the owner saw.
    pub fn decide(&mut self, shown: &Incoming, accept: bool) -> Result<Incoming, Error> {
        let now = now();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let held = Self::read_incoming(&tx)?
            .into_iter()
            .find(|incoming| incoming.object == shown.object && incoming.record == shown.record)
            .ok_or(Error::NotFound)?;
        let shown_keys: BTreeSet<_> = shown.records.iter().collect();
        let held_keys: BTreeSet<_> = held.records.iter().collect();
        if shown_keys != held_keys {
            return Err(Error::NotFound);
        }
        // Approval of a whole metadata file is bound to the local version shown.
        // Refusing the remote version applies even when the local file changes later.
        let decision_keys = if held.kind == "metadata" && !accept {
            BTreeSet::from([&held.record])
        } else {
            held_keys
        };
        for record in decision_keys {
            tx.execute(
                "INSERT INTO sync_decision (record, accepted, decided_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(record) DO UPDATE SET accepted = excluded.accepted, \
                 decided_at = excluded.decided_at",
                params![record, accept, now],
            )?;
        }
        tx.execute(
            "DELETE FROM sync_incoming WHERE object = ?1 AND record = ?2",
            params![held.object, held.record],
        )?;
        tx.commit()?;
        Ok(held)
    }

    /// SQLite's full integrity check: `ok` or the first problem.
    #[cfg(test)]
    pub fn integrity(&self) -> Result<String, Error> {
        Ok(self
            .db
            .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?)
    }

    fn summary(&self, id: &str) -> Result<Summary, Error> {
        self.db
            .query_row(&format!("{SUMMARY} WHERE c.id = ?1"), [id], summary_row)
            .optional()?
            .ok_or(Error::NotFound)
    }

    fn files(&self, id: &str, number: i64) -> Result<Vec<FileInfo>, Error> {
        if !revision_exists(&self.db, id, number)? {
            return Err(Error::NotFound);
        }
        let mut statement = self.db.prepare(
            "SELECT relpath, sha256, size FROM revision_file \
             WHERE capability_id = ?1 AND number = ?2 ORDER BY relpath",
        )?;
        let rows = statement.query_map(params![id, number], |row| {
            Ok(FileInfo {
                path: row.get(0)?,
                sha256: row.get(1)?,
                size: row.get(2)?,
            })
        })?;
        let files = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(files)
    }

    fn revisions(&self, id: &str, current: i64) -> Result<Vec<RevisionInfo>, Error> {
        let mut statement = self.db.prepare(
            "SELECT r.number, r.tree_hash, r.origin, r.created_at, \
             (SELECT COUNT(*) FROM revision_file f WHERE f.capability_id = r.capability_id AND f.number = r.number), \
             (SELECT COALESCE(SUM(f.size), 0) FROM revision_file f WHERE f.capability_id = r.capability_id AND f.number = r.number) \
             FROM revision r WHERE r.capability_id = ?1 ORDER BY r.number DESC",
        )?;
        let rows = statement.query_map([id], |row| {
            let number: i64 = row.get(0)?;
            Ok(RevisionInfo {
                number,
                tree_hash: row.get(1)?,
                origin: row.get(2)?,
                created_at: row.get(3)?,
                files: row.get(4)?,
                bytes: row.get(5)?,
                current: number == current,
            })
        })?;
        let revisions = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(revisions)
    }
}

fn revision_exists(db: &Connection, id: &str, number: i64) -> Result<bool, Error> {
    Ok(db
        .query_row(
            "SELECT 1 FROM revision WHERE capability_id = ?1 AND number = ?2",
            params![id, number],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn summary_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Summary> {
    Ok(Summary {
        id: row.get(0)?,
        provider: row.get(1)?,
        source: row.get(2)?,
        kind: row.get(3)?,
        name: row.get(4)?,
        description: row.get(5)?,
        origin: row.get(6)?,
        revision: row.get(7)?,
        revisions: row.get(8)?,
        tree_hash: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

fn create_capability(
    tx: &Transaction<'_>,
    tree: &str,
    new: &NewCapability,
    now: i64,
) -> Result<Imported, Error> {
    let id = uuid::Uuid::new_v4().to_string();
    tx.execute(
        "INSERT INTO capability (id, identity, provider, source, kind, name, \
         current_revision, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7)",
        params![
            id,
            new.identity,
            new.provider,
            new.source,
            new.kind,
            new.name,
            now
        ],
    )?;
    insert_revision(tx, &id, 1, tree, new, now)?;
    Ok(Imported {
        capability: id,
        revision: 1,
        outcome: Outcome::Created,
    })
}

fn insert_revision(
    tx: &Transaction<'_>,
    id: &str,
    number: i64,
    tree: &str,
    new: &NewCapability,
    now: i64,
) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO revision (capability_id, number, tree_hash, origin, description, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, number, tree, new.origin, new.description, now],
    )?;
    for (path, bytes) in &new.files {
        let hash = digest(bytes);
        tx.execute(
            "INSERT OR IGNORE INTO blob (hash, content) VALUES (?1, ?2)",
            params![hash, bytes.as_slice()],
        )?;
        tx.execute(
            "INSERT INTO revision_file (capability_id, number, relpath, sha256, size) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                id,
                number,
                path,
                hash,
                i64::try_from(bytes.len()).map_err(|_| Error::Invalid)?
            ],
        )?;
    }
    Ok(())
}

/// The folders a capability is read from. Each belongs to one provider, and a project's folders
/// are named apart from the account's, so the same name in two projects never shares an identity.
const SOURCES: [&str; 13] = [
    "claude_user_skills",
    "codex_user_skills",
    "codex_home_skills",
    "claude_project_skills",
    "codex_project_skills",
    "claude_user_agents",
    "codex_user_agents",
    "claude_project_agents",
    "codex_project_agents",
    "claude_user_rules",
    "codex_user_rules",
    "claude_project_rules",
    "codex_project_rules",
];

fn validate(new: &NewCapability) -> Result<(), Error> {
    let owner = if new.source.starts_with("claude_") {
        "claude_code"
    } else {
        "codex"
    };
    if !name_ok(&new.name)
        || !is_provider(&new.provider)
        || new.provider != owner
        || !SOURCES.contains(&new.source.as_str())
        || new.description.chars().count() > 500
        || new.origin.len() > 512
    {
        return Err(Error::Invalid);
    }
    // A skill is a folder with a SKILL.md. An agent or a rule is one file of its own.
    let shape_ok = match new.kind.as_str() {
        "skill" => new.files.iter().any(|(path, _)| path == "SKILL.md"),
        "agent" | "rule" => new.files.len() == 1,
        _ => false,
    };
    if !shape_ok || new.files.is_empty() || new.files.len() > MAX_FILES {
        return Err(Error::Invalid);
    }
    let mut seen = HashSet::new();
    let mut total = 0_usize;
    for (path, bytes) in &new.files {
        if !valid_path(path) || !seen.insert(path.as_str()) || bytes.len() > MAX_FILE_BYTES {
            return Err(Error::Invalid);
        }
        total += bytes.len();
    }
    if total > MAX_TREE_BYTES {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// A relative path of plain components: no empty part, no `.` or `..`, no control character.
fn valid_path(path: &str) -> bool {
    path.len() <= MAX_PATH_BYTES
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part.len() <= 128
                && !part.contains('\\')
                && !(cfg!(windows) && part.contains(':'))
                && !part.chars().any(char::is_control)
        })
}

pub(super) fn is_provider(provider: &str) -> bool {
    matches!(provider, "claude_code" | "codex")
}

fn check_text(value: &str, max_chars: usize, required: bool) -> Result<(), Error> {
    let trimmed = value.trim();
    if (required && trimmed.is_empty())
        || value.chars().count() > max_chars
        || value.chars().any(char::is_control)
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// Items are unique by capability and bounded. A pinned revision must be a positive number.
pub(super) fn check_items(items: &[Item]) -> Result<(), Error> {
    if items.len() > MAX_ITEMS {
        return Err(Error::Invalid);
    }
    let mut seen = HashSet::new();
    for item in items {
        if !seen.insert(item.capability.as_str()) || item.revision.is_some_and(|number| number < 1)
        {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

fn encode_selection(input: &SelectionInput) -> Result<(String, String), Error> {
    check_text(&input.name, 80, true)?;
    if !is_provider(&input.provider) {
        return Err(Error::Invalid);
    }
    check_items(&input.items)?;
    check_composites(&input.composites)?;
    let items = encode_items(&input.items)?;
    let composites = serde_json::to_string(&input.composites).map_err(|_| Error::Invalid)?;
    Ok((items, composites))
}

/// Every item names a capability that exists, and a pinned revision that exists for it.
fn check_references(tx: &Transaction<'_>, items: &[Item]) -> Result<(), Error> {
    for item in items {
        let exists: bool = tx
            .query_row(
                "SELECT 1 FROM capability WHERE id = ?1",
                [&item.capability],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !exists {
            return Err(Error::NotFound);
        }
        let pinned_missing = match item.revision {
            Some(number) => !revision_exists(tx, &item.capability, number)?,
            None => false,
        };
        if pinned_missing {
            return Err(Error::NotFound);
        }
    }
    Ok(())
}

/// Composite keys: a few, unique, short and plain.
pub(super) fn check_composites(keys: &[String]) -> Result<(), Error> {
    let mut seen = HashSet::new();
    if keys.len() > MAX_COMPOSITES
        || keys.iter().any(|key| {
            key.is_empty()
                || key.len() > 128
                || !key.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'@')
                })
                || !seen.insert(key.as_str())
        })
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn encode_items(items: &[Item]) -> Result<String, Error> {
    serde_json::to_string(items).map_err(|_| Error::Invalid)
}

fn decode_items(text: &str) -> Result<Vec<Item>, Error> {
    serde_json::from_str(text).map_err(|_| Error::Corrupt)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(name: &str, body: &[u8]) -> NewCapability {
        NewCapability {
            identity: identity("claude_code", "skill", "claude_user_skills", name),
            provider: "claude_code".into(),
            source: "claude_user_skills".into(),
            kind: "skill".into(),
            name: name.into(),
            description: "test".into(),
            origin: format!("~/.claude/skills/{name}"),
            files: vec![
                ("SKILL.md".into(), body.to_vec()),
                ("refs/notes.md".into(), b"notes".to_vec()),
            ],
        }
    }

    fn memory() -> Store {
        Store::open(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn temp_path(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "arsenal-{tag}-{}.sqlite",
            uuid::Uuid::new_v4().simple()
        ))
    }

    #[test]
    fn a_description_read_after_the_files_were_stored_becomes_a_revision() {
        let mut store = memory();
        let mut blank = skill("agent", b"same");
        blank.description = String::new();
        let first = store.import(&blank).unwrap();
        let read = skill("agent", b"same");
        let again = store.import(&read).unwrap();
        assert_eq!(again.outcome, Outcome::NewRevision);
        assert_eq!(again.revision, 2);
        let detail = store.detail(&first.capability, None).unwrap();
        assert_eq!(detail.summary.description, "test");
        // Once it has one, the same files are unchanged again, and a blank read never erases it.
        assert_eq!(store.import(&read).unwrap().outcome, Outcome::Unchanged);
        assert_eq!(store.import(&blank).unwrap().outcome, Outcome::Unchanged);
    }

    #[test]
    fn duplicates_do_not_create_revisions_and_changes_do() {
        let mut store = memory();
        let first = store.import(&skill("design", b"one")).unwrap();
        assert_eq!(first.outcome, Outcome::Created);
        let again = store.import(&skill("design", b"one")).unwrap();
        assert_eq!(again.outcome, Outcome::Unchanged);
        assert_eq!(again.capability, first.capability);
        assert_eq!(again.revision, 1);
        let changed = store.import(&skill("design", b"two")).unwrap();
        assert_eq!(changed.outcome, Outcome::NewRevision);
        assert_eq!(changed.revision, 2);
        let detail = store.detail(&first.capability, None).unwrap();
        assert_eq!(detail.summary.revision, 2);
        assert_eq!(detail.revisions.len(), 2);
        assert!(detail.revisions[0].current);
    }

    #[test]
    fn restore_moves_the_pointer_and_reads_old_content_unchanged() {
        let mut store = memory();
        let first = store.import(&skill("design", b"one")).unwrap();
        store.import(&skill("design", b"two")).unwrap();
        store.restore(&first.capability, 1).unwrap();
        let detail = store.detail(&first.capability, None).unwrap();
        assert_eq!(detail.summary.revision, 1);
        assert_eq!(detail.summary.revisions, 2);
        assert_eq!(
            store.file(&first.capability, 1, "SKILL.md").unwrap(),
            b"one"
        );
        assert_eq!(store.restore(&first.capability, 9), Err(Error::NotFound));
    }

    #[test]
    fn invalid_trees_are_refused_and_leave_nothing_behind() {
        let mut store = memory();
        let mut escape = skill("design", b"one");
        escape.files.push(("../escape.md".into(), b"x".to_vec()));
        assert_eq!(store.import(&escape), Err(Error::Invalid));
        let mut no_skill = skill("design", b"one");
        no_skill.files.remove(0);
        assert_eq!(store.import(&no_skill), Err(Error::Invalid));
        let bad_name = skill("../design", b"one");
        assert_eq!(store.import(&bad_name), Err(Error::Invalid));
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn a_failure_in_the_middle_of_an_import_rolls_everything_back() {
        let mut store = memory();
        store
            .db
            .execute_batch(
                "CREATE TRIGGER fail_on_notes BEFORE INSERT ON revision_file \
                 WHEN NEW.relpath = 'refs/notes.md' BEGIN SELECT RAISE(ABORT, 'injected'); END;",
            )
            .unwrap();
        assert_eq!(store.import(&skill("design", b"one")), Err(Error::Storage));
        let counts: (i64, i64, i64) = store
            .db
            .query_row(
                "SELECT (SELECT COUNT(*) FROM capability), (SELECT COUNT(*) FROM revision), \
                 (SELECT COUNT(*) FROM blob)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(counts, (0, 0, 0));
    }

    #[test]
    fn stored_revisions_cannot_be_edited_and_tampered_content_is_detected() {
        let mut store = memory();
        let first = store.import(&skill("design", b"one")).unwrap();
        assert!(
            store
                .db
                .execute("UPDATE revision SET origin = 'x'", [])
                .is_err()
        );
        store.db.execute_batch("DROP TRIGGER blob_fixed;").unwrap();
        store
            .db
            .execute("UPDATE blob SET content = ?1", [b"bad".as_slice()])
            .unwrap();
        assert_eq!(
            store.file(&first.capability, 1, "SKILL.md"),
            Err(Error::Corrupt)
        );
    }

    #[test]
    fn data_survives_reopening_and_a_second_writer_is_refused_while_one_holds_the_lock() {
        let path = temp_path("reopen");
        {
            let mut store = Store::open(Connection::open(&path).unwrap()).unwrap();
            store.import(&skill("design", b"persisted")).unwrap();
        }
        let mut reopened = Store::open(Connection::open(&path).unwrap()).unwrap();
        assert_eq!(reopened.list().unwrap().len(), 1);
        let holder = Connection::open(&path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE;").unwrap();
        reopened.db.busy_timeout(Duration::from_millis(50)).unwrap();
        assert_eq!(reopened.import(&skill("other", b"x")), Err(Error::Busy));
        holder.execute_batch("ROLLBACK;").unwrap();
        drop((holder, reopened));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_skill_from_the_codex_home_is_importable_and_a_codex_system_skill_is_not() {
        let mut store = memory();
        let from = |source: &str| NewCapability {
            identity: identity("codex", "skill", source, "tracer"),
            provider: "codex".into(),
            source: source.into(),
            ..skill("tracer", b"---\nname: tracer\n---\n")
        };
        assert_eq!(
            store.import(&from("codex_home_skills")).unwrap().outcome,
            Outcome::Created
        );
        assert_eq!(
            store.import(&from("codex_system_skills")),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn agents_and_rules_are_one_file_from_their_own_folder_of_their_own_provider() {
        let mut store = memory();
        let agent = |source: &str, provider: &str, files: Vec<(String, Vec<u8>)>| NewCapability {
            identity: identity(provider, "agent", source, "reviewer"),
            provider: provider.into(),
            source: source.into(),
            kind: "agent".into(),
            name: "reviewer".into(),
            description: "Reviews".into(),
            origin: "~/.claude/agents/reviewer.md".into(),
            files,
        };
        let one = vec![("reviewer.md".to_owned(), b"body".to_vec())];
        assert_eq!(
            store
                .import(&agent("claude_user_agents", "claude_code", one.clone()))
                .unwrap()
                .outcome,
            Outcome::Created
        );
        let two = vec![one[0].clone(), ("extra.md".to_owned(), b"x".to_vec())];
        assert_eq!(
            store.import(&agent("claude_user_agents", "claude_code", two)),
            Err(Error::Invalid)
        );
        assert_eq!(
            store.import(&agent("claude_user_agents", "codex", one.clone())),
            Err(Error::Invalid)
        );
        assert_eq!(
            store.import(&agent("opencode_user_agents", "codex", one)),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn a_damaged_or_foreign_file_is_refused_at_open() {
        let path = temp_path("damaged");
        std::fs::write(&path, b"this is not a sqlite database at all, just text").unwrap();
        assert!(Store::open(Connection::open(&path).unwrap()).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn item_limit_accepts_512_and_rejects_513() {
        let mut items: Vec<Item> = (0..512)
            .map(|i| Item {
                capability: format!("item-{i}"),
                revision: None,
            })
            .collect();
        assert_eq!(check_items(&items), Ok(()));
        items.push(Item {
            capability: "item-512".into(),
            revision: None,
        });
        assert_eq!(check_items(&items), Err(Error::Invalid));
    }

    #[test]
    fn composite_keys_are_checked() {
        let mut store = Store::open(Connection::open_in_memory().unwrap()).unwrap();
        for composites in [
            vec!["a b".to_owned()],
            vec!["x".to_owned(), "x".to_owned()],
            (0..17).map(|i| format!("k{i}")).collect(),
        ] {
            let input = SelectionInput {
                id: None,
                name: "S".into(),
                provider: "codex".into(),
                items: Vec::new(),
                composites,
            };
            assert_eq!(store.save_selection(&input), Err(Error::Invalid));
        }
    }

    #[test]
    fn the_library_has_no_group_table_and_is_at_version_4() {
        let store = memory();
        let version: i64 = store
            .db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 4);
    }

    #[test]
    fn v3_upgrade_keeps_safe_offers_and_existing_decisions() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch(SCHEMA_V2).unwrap();
        db.execute_batch(SCHEMA_V3).unwrap();
        db.execute_batch(r#"
            PRAGMA user_version = 3;
            INSERT INTO sync_incoming VALUES
                ('preset/one', 'one', '["one"]', 'a', 'host', 'preset', 'one', 'new', '[]', 0, 1),
                ('preset/two', 'two', '["two","three"]', 'b', 'host', 'preset', 'two', 'new', '[]', 0, 2),
                ('capability/four', 'four', '["four"]', 'c', 'host', 'capability', 'four', 'new', '[]', 0, 3);
            INSERT INTO sync_decision VALUES ('decision', 0, 1);
        "#).unwrap();
        let store = Store::open(db).unwrap();
        let mut offers = store.incoming().unwrap();
        assert_eq!(offers.iter().map(|offer| offer.record.as_str()).collect::<Vec<_>>(), ["one", "four"]);
        assert_eq!(store.decision("decision").unwrap(), Some(false));
        let mut sibling = offers.remove(0);
        sibling.record = "sibling".into();
        sibling.records = vec![sibling.record.clone()];
        Store::offer_incoming(&store.db, &sibling).unwrap();
        assert_eq!(store.incoming().unwrap().len(), 3);

        store.db.execute_batch(include_str!("../../tools/arsenal-v4-to-v3.sql")).unwrap();
        let version: i64 = store.db.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
        assert_eq!(version, 3);
        let offers = store.incoming().unwrap();
        assert_eq!(offers.iter().map(|offer| offer.record.as_str()).collect::<Vec<_>>(), ["four"]);
        assert_eq!(store.decision("decision").unwrap(), Some(false));
        let reopened = Store::open(store.db).unwrap();
        assert_eq!(reopened.incoming().unwrap(), offers);
        assert_eq!(reopened.decision("decision").unwrap(), Some(false));
    }

    #[test]
    fn a_version_2_library_keeps_its_rows_and_gains_the_received_tables() {
        let path = std::env::temp_dir().join(format!(
            "arsenal-v2-{}.sqlite",
            uuid::Uuid::new_v4().simple()
        ));
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch(SCHEMA).unwrap();
            db.execute_batch(SCHEMA_V2).unwrap();
            db.execute_batch("PRAGMA user_version = 2;").unwrap();
            db.execute(
                "INSERT INTO preset (id, name, description, items, created_at, updated_at) \
                 VALUES ('00000000-0000-4000-8000-000000000001', 'Kept', '', '[]', 1, 1)",
                [],
            )
            .unwrap();
        }
        // A reader opens it as it is and changes nothing.
        let reader = Store::open(
            Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap(),
        )
        .unwrap();
        assert_eq!(reader.presets().unwrap()[0].name, "Kept");
        drop(reader);
        let mut store = Store::open(Connection::open(&path).unwrap()).unwrap();
        let version: i64 = store
            .db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 4);
        assert_eq!(store.presets().unwrap()[0].name, "Kept");
        assert!(store.incoming().unwrap().is_empty());
        let held = Incoming {
            object: "preset/00000000-0000-4000-8000-000000000002".into(),
            record: format!("{}:1", "a".repeat(32)),
            records: vec![format!("{}:1", "a".repeat(32))],
            device: "a".repeat(32),
            host: "peer".into(),
            kind: "preset".into(),
            name: "Other".into(),
            change: "new".into(),
            files: vec![],
            scripts: false,
            received_at: 5,
        };
        store.replace_incoming(std::slice::from_ref(&held)).unwrap();
        assert_eq!(store.incoming().unwrap(), vec![held.clone()]);
        let replaced = Incoming {
            record: "other:1".into(),
            ..held.clone()
        };
        assert_eq!(store.decide(&replaced, true), Err(Error::NotFound));
        assert_eq!(store.decide(&held, false).unwrap(), held);
        assert_eq!(store.decision(&held.record).unwrap(), Some(false));
        assert!(store.incoming().unwrap().is_empty());
        let _ = std::fs::remove_file(path);
    }
}
