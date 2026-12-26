//! Display and settings files use a separate journal so an older console can still
//! acknowledge every capability, preset and selection record it understands.
use super::*;
use crate::native::store::write_atomic;

pub(super) const FILES: [&str; 12] = [
    super::super::sheet::FILE,
    super::super::sheet::FILE_EN,
    super::super::order::FILE,
    // The owner's settings. A file is one unit: edits of the same file on two computers before
    // either saw the other keep one and back up the other.
    // ponytail: whole-file versions; merge by key if those backups ever matter.
    "environment.json",
    "environment-codex.json",
    "project-instructions.json",
    "role-instructions.json",
    "roles.json",
    "arsenal-cases.json",
    "arsenal-choices.json",
    // Nothing reads these two any more; they stay so that records already published are not refused.
    "groups.json",
    "arsenal-themes.json",
];
const MAX_SETTINGS_BYTES: u64 = 2 * 1024 * 1024;
const BACKUPS: &str = ".arsenal-sync-backups";
pub(super) const STALE: &str = "local metadata changed; review the received version again";
const COPY: &str = "conflict_copy";

fn max_bytes(name: &str) -> Option<u64> {
    match name {
        super::super::sheet::FILE | super::super::sheet::FILE_EN => Some(super::super::sheet::MAX_BYTES),
        super::super::order::FILE => Some(super::super::order::MAX_BYTES),
        _ => FILES.contains(&name).then_some(MAX_SETTINGS_BYTES),
    }
}

pub(super) fn check_record(name: &str, kind: &str, body: &Body) -> Result<(), &'static str> {
    match (kind, max_bytes(name), body) {
        ("metadata", Some(max), Body::Metadata(blob))
            if blob
                .as_ref()
                .is_none_or(|blob| hex64(&blob.sha256) && (1..=max).contains(&blob.size)) =>
        {
            Ok(())
        }
        _ => Err("bad metadata record"),
    }
}

fn state_paths(paths: &Paths) -> Paths {
    Paths {
        shared: paths.shared.clone(),
        local: paths.local.join("metadata"),
        metadata: None,
    }
}

fn snapshot(dir: &Dir, name: &str) -> Result<Option<Vec<u8>>, String> {
    let max = max_bytes(name).ok_or("unsupported metadata file")?;
    read_snapshot(dir, name, max)
}

fn read_snapshot(dir: &Dir, name: &str, max: u64) -> Result<Option<Vec<u8>>, String> {
    let Some(file) = dir.file(name)? else {
        return Ok(None);
    };
    if file.metadata().map_err(|error| error.to_string())?.len() > max {
        return Err("metadata file is too large".into());
    }
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > max {
        return Err("metadata file is too large".into());
    }
    Ok(Some(bytes))
}

pub(in crate::arsenal) fn valid(name: &str, bytes: &[u8]) -> Result<(), &'static str> {
    // Scan every decoded string in the validated JSON, including earlier
    // values for duplicate map keys that deserialization would discard.
    let mut rest = bytes;
    let mut strings = String::new();
    // `"password": "x"` as `password=x`: apart, neither half says it is a secret.
    let mut key: Option<String> = None;
    while let Some(start) = rest.iter().position(|&byte| byte == b'"') {
        let mut token = serde_json::Deserializer::from_slice(&rest[start..]).into_iter::<String>();
        let text = token
            .next()
            .and_then(Result::ok)
            .ok_or("invalid metadata file")?;
        strings.push_str(&text);
        strings.push('\n');
        rest = &rest[start + token.byte_offset()..];
        if let Some(key) = key.take() {
            strings.push_str(&format!("{key}={text}\n"));
        }
        if rest.trim_ascii_start().starts_with(b":") {
            let after = rest.trim_ascii_start()[1..].trim_ascii_start();
            // In these two files `key` names an entry ("skill/name"); its value is still scanned.
            let entry = text == "key" && matches!(name, "arsenal-cases.json" | "arsenal-choices.json");
            key = (after.starts_with(b"\"") && !entry).then_some(text);
        }
    }
    // A real token, URL password, private key or assigned secret blocks. Two shapes in ordinary
    // documentation do not: a long path that only looks like a token, and `--password=<value>`.
    let named = strings
        .lines()
        .filter(|line| !line.contains("=<"))
        .collect::<Vec<_>>()
        .join("\n");
    if crate::agentconfig::catalogue::credential_text(&strings)
        || crate::agentconfig::redact::text(&named)
            .found
            .iter()
            .any(|class| *class != crate::agentconfig::redact::SecretClass::TokenShape)
    {
        return Err("metadata may hold a credential");
    }
    let valid_schema = match name {
        super::super::sheet::FILE | super::super::sheet::FILE_EN => {
            super::super::sheet::valid_file(bytes)
        }
        super::super::order::FILE => super::super::order::valid_file(bytes),
        // Never a shape its reader would refuse: that would replace a good file with a dead one.
        "environment.json" | "environment-codex.json" => {
            super::super::environment::valid_file(name, bytes)
        }
        "project-instructions.json" => super::super::project_instructions::valid_file(bytes),
        "role-instructions.json" => super::super::role_instructions::valid_file(bytes),
        "roles.json" => super::super::roles::valid_file(bytes),
        "arsenal-cases.json" | "arsenal-choices.json" => {
            super::super::cases::valid_file(name, bytes)
        }
        "groups.json" | "arsenal-themes.json" => {
            serde_json::from_slice::<serde_json::Value>(bytes)
                .is_ok_and(|value| value.is_object() || value.is_array())
        }
        _ => false,
    };
    if !valid_schema {
        return Err("invalid metadata file");
    }
    Ok(())
}

fn contents(bytes: Option<&[u8]>) -> Body {
    Body::Metadata(bytes.map(|bytes| MetadataBlob {
        sha256: store::digest(bytes),
        size: bytes.len() as u64,
    }))
}

fn baseline(content: &str, synced: Option<&Synced>) -> String {
    format!(
        "{content}/{}",
        synced
            .and_then(|synced| synced.record.as_deref())
            .unwrap_or_default()
    )
}

fn consent(record: &Record, baseline: &str, copy: bool) -> String {
    format!("{}@{baseline}/{}", record.decision_key(), u8::from(copy))
}

pub(super) fn baseline_is_current(paths: &Paths, offer: &Incoming) -> Result<bool, String> {
    let Some(directory) = &paths.metadata else {
        return Ok(false);
    };
    let name = offer
        .object
        .strip_prefix("metadata/")
        .ok_or("bad metadata offer")?;
    max_bytes(name).ok_or("bad metadata offer")?;
    let directory = Dir::private(directory)?;
    let content = content_of(&contents(snapshot(&directory, name)?.as_deref()));
    let local = load_local_existing(&state_paths(paths));
    let synced = local
        .as_ref()
        .and_then(|local| local.objects.get(&offer.object));
    let expected = format!(
        "{}@{}/{}",
        offer.record,
        baseline(&content, synced),
        u8::from(offer.change == COPY)
    );
    Ok(offer.records.as_slice() == [expected])
}

pub(super) fn preview(
    store: &Store,
    paths: &Paths,
    offer: &Incoming,
) -> Result<MetadataPreview, String> {
    if offer.kind != "metadata"
        || !store
            .incoming()
            .map_err(store_text)?
            .iter()
            .any(|held| held == offer)
        || !baseline_is_current(paths, offer)?
    {
        return Err(STALE.into());
    }
    let name = offer
        .object
        .strip_prefix("metadata/")
        .ok_or("bad metadata offer")?;
    let paths_for_read = state_paths(paths);
    let (records, _) = read_channel_records(
        &paths_for_read,
        &mut Cache::new(),
        METADATA_DEVICES,
        METADATA_SCHEMA,
    )?;
    let record = records
        .iter()
        .find(|record| record.object == offer.object && record.decision_key() == offer.record)
        .ok_or("metadata version unavailable")?;
    // A journal can change before the inbox is refreshed.
    let views = materialize(&records);
    let view = views
        .get(&offer.object)
        .filter(|view| view.complete)
        .ok_or(STALE)?;
    if !view.heads.iter().any(|&i| records[i].id() == record.id())
        || (view.conflict && records[view.chosen].body != record.body) != (offer.change == COPY)
    {
        return Err(STALE.into());
    }
    let Body::Metadata(blob) = &record.body else {
        return Err("metadata version unavailable".into());
    };
    let incoming = if let Some(blob) = blob {
        let dir = Dir::open(paths, &["v1", "blobs"], false)?.ok_or("metadata blob unavailable")?;
        let bytes = read_snapshot(&dir, &blob.sha256, blob.size)?
            .filter(|bytes| bytes.len() as u64 == blob.size && store::digest(bytes) == blob.sha256)
            .ok_or("metadata blob unavailable")?;
        valid(name, &bytes)?;
        Some(bytes)
    } else {
        None
    };
    let directory = Dir::private(
        paths
            .metadata
            .as_ref()
            .ok_or("local metadata unavailable")?,
    )?;
    let current = snapshot(&directory, name)?;
    Ok(preview_entries(
        name,
        current.as_deref(),
        incoming.as_deref(),
    ))
}

fn preview_entries(name: &str, local: Option<&[u8]>, incoming: Option<&[u8]>) -> MetadataPreview {
    const MAX_BYTES: usize = 12 * 1024;
    let field = if matches!(name, super::super::sheet::FILE | super::super::sheet::FILE_EN) {
        "sheets"
    } else {
        "items"
    };
    let entries = |bytes: Option<&[u8]>| {
        bytes
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
            .and_then(|mut value| value[field].take().as_object().cloned())
            .unwrap_or_default()
    };
    let before = entries(local);
    let after = entries(incoming);
    let mut preview = MetadataPreview {
        removed: before
            .keys()
            .filter(|key| !after.contains_key(*key))
            .count(),
        ..MetadataPreview::default()
    };
    let mut shown = serde_json::Map::new();
    let mut budget = MAX_BYTES - 4;
    for (key, value) in after {
        match before.get(&key) {
            Some(old) if old == &value => continue,
            Some(_) => preview.changed += 1,
            None => preview.added += 1,
        }
        let estimate = serde_json::to_string_pretty(&value).map_or(MAX_BYTES, |text| {
            // Include key escaping, two-space nesting and separators.
            let key = serde_json::to_string(&key).unwrap_or_default();
            key.len() + text.len() + 2 * text.lines().count() + 8
        });
        if estimate <= budget {
            budget -= estimate;
            shown.insert(key, value);
        } else {
            preview.omitted += 1;
        }
    }
    if !shown.is_empty() {
        preview.entries = serde_json::to_string_pretty(&shown).unwrap_or_default();
    }
    preview
}

pub(super) fn was_applied(paths: &Paths, record: &str) -> bool {
    load_local_existing(&state_paths(paths))
        .is_some_and(|local| local.metadata_seen.contains(record))
}

pub(super) fn reconcile(
    store: &Store,
    paths: &Paths,
    host: &str,
    device: &str,
) -> Result<(Status, Vec<Incoming>), String> {
    let Some(directory) = &paths.metadata else {
        return Ok((Status::default(), Vec::new()));
    };
    let directory = Dir::private(directory)?;
    let paths = state_paths(paths);
    make_dir(&paths.staging()).map_err(|error| error.to_string())?;
    let mut local = match load_local_existing(&paths) {
        Some(local) if local.device == device => local,
        Some(_) => return Err("metadata journal has a different local device".into()),
        None if fs::symlink_metadata(paths.local.join("state.json")).is_ok() => {
            return Err("invalid metadata journal state".into());
        }
        None => Local {
            device: device.to_owned(),
            next_seq: 1,
            published: Some(BTreeMap::new()),
            ..Local::default()
        },
    };
    let journal = Dir::open(&paths, &["v1", METADATA_DEVICES, device], true)?
        .ok_or("metadata journal unavailable")?;
    let blobs = Dir::open(&paths, &["v1", "blobs"], false)?.ok_or("metadata blobs unavailable")?;
    let mut cache = Cache::new();
    let mut rounds = 0;
    let (records, pending, held, offers) = loop {
        rounds += 1;
        let prior_seq = local.next_seq;
        let (records, refused_files) =
            read_channel_records(&paths, &mut cache, METADATA_DEVICES, METADATA_SCHEMA)?;
        note_rejected(&mut local, &refused_files);
        let views = materialize(&records);
        let mut pending = BTreeMap::new();
        let mut held = BTreeSet::new();
        let mut offers = Vec::new();
        let mut reads = BlobReads::new(MAX_BLOB_BYTES_PER_RUN);
        for name in FILES {
            let key = format!("metadata/{name}");
            let versions = views.get(&key);
            let result = reconcile_file(
                store,
                &paths,
                host,
                &directory,
                &journal,
                &blobs,
                &mut local,
                &records,
                versions,
                name,
                &key,
                &mut reads,
                &mut offers,
            );
            match result {
                Ok(true) => {
                    held.insert(key);
                }
                Ok(false) => {}
                Err(detail) => {
                    pending.insert(key, note("metadata", name, &detail));
                }
            }
        }
        if prior_seq == local.next_seq || rounds == ROUNDS {
            break (records, pending, held, offers);
        }
    };
    save_local(&paths, &local)?;
    write_applied(&paths, &journal, host, &local, &records, &pending, &held)?;
    Ok((
        status(
            &paths,
            host,
            &local,
            &records,
            pending.into_values().collect(),
            METADATA_DEVICES,
        ),
        offers,
    ))
}

#[allow(clippy::too_many_arguments)]
fn reconcile_file(
    store: &Store,
    paths: &Paths,
    host: &str,
    directory: &Dir,
    journal: &Dir,
    blobs: &Dir,
    local: &mut Local,
    records: &[Record],
    view: Option<&View>,
    name: &str,
    key: &str,
    reads: &mut BlobReads,
    offers: &mut Vec<Incoming>,
) -> Result<bool, String> {
    if let Some(backups) = directory.child(BACKUPS, false)? {
        recover(directory, &backups, name)?;
    }
    let before = snapshot(directory, name)?;
    let mut here = contents(before.as_deref());
    let mut current = content_of(&here);
    let known = local.objects.get(key).cloned();
    let previous = known.as_ref().map_or_else(
        || content_of(&Body::Metadata(None)),
        |known| known.content.clone(),
    );
    let mut pending = None;
    if previous != current {
        // Recover a committed replacement even when its record was a concurrent
        // branch or the sender has already published a successor.
        let consent_baseline = baseline(&previous, known.as_ref());
        let mut recovered = None;
        if let Some(view) = view {
            for record in view.all.iter().rev().map(|&index| &records[index]) {
                if content_of(&record.body) == current
                    && decision(store, &consent(record, &consent_baseline, false))? == Some(true)
                {
                    recovered = Some(record);
                    break;
                }
            }
        }
        if let Some(record) = recovered {
            local.metadata_seen.insert(record.decision_key());
            local.objects.insert(
                key.to_owned(),
                Synced {
                    record: Some(record.id()),
                    content: current.clone(),
                },
            );
            local.generation += 1;
        } else if let Some(observed) = received(records, view, &current, known.as_ref())
            && records
                .iter()
                .any(|record| Some(record.id()) == observed.record && local.is_mine(record))
        {
            local.objects.insert(key.to_owned(), observed);
        } else {
            let validated = before.as_deref().map_or(Ok(()), |bytes| valid(name, bytes));
            if let Err(error) = validated {
                pending = Some(error);
            } else {
                if let (Some(bytes), Body::Metadata(Some(blob))) = (&before, &here) {
                    write_blob(paths, blobs, &blob.sha256, bytes)?;
                }
                let base = known.as_ref().and_then(|known| known.record.clone());
                let id = publish(
                    paths,
                    journal,
                    host,
                    local,
                    key,
                    base.clone(),
                    equivalent_heads(records, view, &previous, base.as_deref())?,
                    here.clone(),
                )?;
                local.objects.insert(
                    key.to_owned(),
                    Synced {
                        record: Some(id),
                        content: current.clone(),
                    },
                );
                save_local(paths, local)?;
                return Ok(true);
            }
        }
        save_local(paths, local)?;
    }
    let Some(view) = view else {
        return pending.map_or(Ok(false), |detail| Err(detail.into()));
    };
    if !view.complete {
        return Err("metadata journal is missing parents or has invalid causal references".into());
    }

    let mut held = false;
    let mut replaced = false;
    for index in view.heads.iter().rev() {
        let record = &records[*index];
        let id = record.decision_key();
        let content = content_of(&record.body);
        if local.is_mine(record)
            || local.metadata_seen.contains(&id)
            || local.refused.contains_key(&record.id())
        {
            continue;
        }
        if content == current {
            local.metadata_seen.insert(id);
            continue;
        }
        if decision(store, &id)? == Some(false) {
            continue;
        }
        let Body::Metadata(blob) = &record.body else {
            return Err("metadata journal contains another object kind".into());
        };
        let bytes = if let Some(blob) = blob {
            if blob.size > reads.remaining {
                pending = Some(MORE_NEXT_RUN);
                continue;
            }
            reads.remaining -= blob.size;
            match read_blob(paths, blobs, &blob.sha256, blob.size, reads) {
                Ok(Some(bytes)) => {
                    if let Err(detail) = valid(name, &bytes) {
                        refuse(local, record, detail);
                        continue;
                    }
                    Some(bytes)
                }
                Ok(None) | Err(Applying::Wait(_)) => {
                    pending = Some("metadata contents not received yet");
                    continue;
                }
                Err(Applying::Fail(error)) => return Err(error),
                Err(Applying::Refuse(detail)) => {
                    refuse(local, record, &detail);
                    continue;
                }
            }
        } else {
            None
        };
        let copy = view.conflict && records[view.chosen].body != record.body;
        let consent = consent(record, &baseline(&current, local.objects.get(key)), copy);
        if copy && decision(store, &consent)? == Some(true) {
            if let Some(bytes) = &bytes {
                let backups = directory
                    .child(BACKUPS, true)?
                    .ok_or("metadata backup folder unavailable")?;
                let backup = archive_name(name);
                write_atomic(&backups.at(&backup), bytes).map_err(|error| error.to_string())?;
                push_note(
                    &mut local.conflicts,
                    note(
                        "metadata",
                        name,
                        &format!(
                            "concurrent version from {} kept in {BACKUPS}/{backup}",
                            record.host
                        ),
                    ),
                );
            }
            local.metadata_seen.insert(id);
            save_local(paths, local)?;
            continue;
        }
        if !replaced && decision(store, &consent)? == Some(true) {
            if contents(snapshot(directory, name)?.as_deref()) != here {
                store
                    .forget_metadata_approval(&consent)
                    .map_err(store_text)?;
                return Err(STALE.into());
            }
            let backup = match apply(directory, name, &here, bytes.as_deref(), || {}) {
                Err(error) if error == STALE => {
                    store
                        .forget_metadata_approval(&consent)
                        .map_err(store_text)?;
                    return Err(error);
                }
                result => result?,
            };
            if let Some(backup) = backup {
                push_note(
                    &mut local.conflicts,
                    note(
                        "metadata",
                        name,
                        &format!(
                            "replaced with the version from {}; previous file kept in {backup}",
                            record.host
                        ),
                    ),
                );
            }
            local.metadata_seen.insert(id);
            local.generation += 1;
            current = content;
            here = record.body.clone();
            local.objects.insert(
                key.to_owned(),
                Synced {
                    record: Some(record.id()),
                    content: current.clone(),
                },
            );
            save_local(paths, local)?;
            replaced = true;
            pending = None;
            // An earlier card in this pass was bound to the old local contents.
            offers.retain(|offer| offer.object != key);
            held = true;
            continue;
        }
        let (change, files) = match blob {
            None => ("deleted", Vec::new()),
            Some(blob) => (
                if here == Body::Metadata(None) {
                    "new"
                } else {
                    "changed"
                },
                vec![IncomingFile {
                    path: name.to_owned(),
                    size: blob.size,
                    script: false,
                }],
            ),
        };
        offers.push(offer(
            local,
            key,
            record,
            vec![consent],
            if copy { COPY } else { change },
            name.to_owned(),
            files,
            false,
        ));
        held = true;
    }
    pending.map_or(Ok(held), |detail| Err(detail.into()))
}

fn refuse(local: &mut Local, record: &Record, detail: &str) {
    local.refused.insert(record.id(), detail.to_owned());
    push_note(
        &mut local.rejected,
        note("metadata", &object_name(record), detail),
    );
}

fn archive_name(name: &str) -> String {
    format!("{name}.{}.json", uuid::Uuid::new_v4().simple())
}

fn move_file(from: &Dir, name: &str, to: &Dir, destination: &str) -> Result<(), nix::errno::Errno> {
    nix::fcntl::renameat2(
        Some(from.file.as_raw_fd()),
        Path::new(name),
        Some(to.file.as_raw_fd()),
        Path::new(destination),
        nix::fcntl::RenameFlags::RENAME_NOREPLACE,
    )
}

fn sync_dirs(directory: &Dir, backups: &Dir) -> Result<(), String> {
    nix::port::fs::sync_dir(&backups.file)
        .and_then(|()| nix::port::fs::sync_dir(&directory.file))
        .map_err(|e| e.to_string())
}

/// Recover a detached file after interruption or a stale approval. A writer
/// that already recreated the live path wins, and the detached file is archived.
fn recover(directory: &Dir, backups: &Dir, name: &str) -> Result<(), String> {
    let pending = format!("{name}.pending");
    match fs::symlink_metadata(backups.at(&pending)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
        Ok(_) => {}
    }
    match move_file(backups, &pending, directory, name) {
        Ok(()) => sync_dirs(directory, backups),
        Err(nix::errno::Errno::ENOENT) => Ok(()),
        Err(nix::errno::Errno::EEXIST) => {
            move_file(backups, &pending, backups, &archive_name(name))
                .map_err(|e| e.to_string())?;
            sync_dirs(directory, backups)
        }
        Err(error) => Err(error.to_string()),
    }
}

fn apply(
    directory: &Dir,
    name: &str,
    previous: &Body,
    bytes: Option<&[u8]>,
    before_detach: impl FnOnce(),
) -> Result<Option<String>, String> {
    let backups = directory
        .child(BACKUPS, true)?
        .ok_or("metadata backup folder unavailable")?;
    let pending = format!("{name}.pending");
    let staging = format!("{name}.incoming");
    if let Some(bytes) = bytes {
        write_atomic(&backups.at(&staging), bytes).map_err(|error| error.to_string())?;
    }
    before_detach();
    let had_previous = previous != &Body::Metadata(None);
    let result = (|| {
        if had_previous {
            // Reserve the live path and examine the exact file the rename moved.
            // The received bytes cannot overwrite any file recreated concurrently.
            move_file(directory, name, &backups, &pending).map_err(|error| match error {
                nix::errno::Errno::ENOENT => STALE.to_owned(),
                _ => error.to_string(),
            })?;
            let max = max_bytes(name).ok_or("unsupported metadata file")?;
            let displaced = read_snapshot(&backups, &pending, max);
            if !displaced.is_ok_and(|bytes| contents(bytes.as_deref()) == *previous) {
                return Err(STALE.into());
            }
            sync_dirs(directory, &backups)?;
        }
        if bytes.is_some() {
            move_file(&backups, &staging, directory, name).map_err(|error| match error {
                nix::errno::Errno::EEXIST => STALE.to_owned(),
                _ => error.to_string(),
            })?;
            // Keep the reservation recoverable until the new path is durable.
            sync_dirs(directory, &backups)?;
        }
        let kept = if had_previous {
            let backup = archive_name(name);
            move_file(&backups, &pending, &backups, &backup).map_err(|e| e.to_string())?;
            Some(format!("{BACKUPS}/{backup}"))
        } else {
            None
        };
        sync_dirs(directory, &backups)?;
        Ok(kept)
    })();
    if result.is_err() {
        recover(directory, &backups, name)?;
        let _ = fs::remove_file(backups.at(&staging));
    }
    result
}

pub(super) fn read_status(paths: &Paths, host: &str) -> Result<Status, String> {
    let paths = state_paths(paths);
    let Some(local) = load_local_existing(&paths) else {
        return Ok(Status::default());
    };
    let (records, _) =
        read_channel_records(&paths, &mut Cache::new(), METADATA_DEVICES, METADATA_SCHEMA)?;
    Ok(status(
        &paths,
        host,
        &local,
        &records,
        Vec::new(),
        METADATA_DEVICES,
    ))
}

pub(super) fn merge_status(base: &mut Status, metadata: Result<Status, String>) {
    let metadata = match metadata {
        Ok(status) => status,
        Err(error) => {
            base.error = Some(format!("metadata sync: {error}"));
            return;
        }
    };
    base.generation += metadata.generation;
    base.published += metadata.published;
    base.pending.extend(metadata.pending);
    base.conflicts.extend(metadata.conflicts);
    base.rejected.extend(metadata.rejected);
    for peer in metadata.peers {
        if let Some(existing) = base
            .peers
            .iter_mut()
            .find(|base| base.device == peer.device)
        {
            existing.applied_mine += peer.applied_mine;
            existing.published_mine += peer.published_mine;
            existing.last_heard = existing.last_heard.max(peer.last_heard);
        } else {
            base.peers.push(peer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_and_deletion_restore_the_exact_edit_that_raced_with_approval() {
        for incoming in [Some(b"received".as_slice()), None] {
            let dir = std::env::temp_dir().join(format!("metadata-race-{}", uuid::Uuid::new_v4()));
            let directory = Dir::private(&dir).unwrap();
            let name = super::FILES[1];
            let path = dir.join(name);
            let local = b"approved baseline";
            let newer = b"new local edit";
            write_atomic(&path, local).unwrap();
            let expected = contents(Some(local));
            assert_eq!(
                apply(&directory, name, &expected, incoming, || {
                    write_atomic(&path, newer).unwrap();
                }),
                Err(STALE.into()),
            );
            assert_eq!(fs::read(&path).unwrap(), newer);
            assert_eq!(fs::read_dir(dir.join(BACKUPS)).unwrap().count(), 0);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn an_interrupted_reservation_restores_the_local_file() {
        let dir = std::env::temp_dir().join(format!("metadata-recover-{}", uuid::Uuid::new_v4()));
        let directory = Dir::private(&dir).unwrap();
        let backups = directory.child(BACKUPS, true).unwrap().unwrap();
        let name = super::FILES[1];
        write_atomic(
            &backups.at(&format!("{name}.pending")),
            b"detached local edit",
        )
        .unwrap();
        recover(&directory, &backups, name).unwrap();
        assert_eq!(fs::read(dir.join(name)).unwrap(), b"detached local edit");
        fs::remove_dir_all(dir).unwrap();
    }
}
