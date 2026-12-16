// One-time shadow migration for the normalized shelf stores.
//
// This copies the current folder/subfolder records, feed order, deleted-path
// suppression list, and min-fight skip list into SQLite tables. Once the
// backfill commits, SQL is authoritative for Folders; the JSON mirrors are
// kept for rollback and for settings saves that do not own folder data.
// Nothing here deletes or rewrites the old JSON on migration.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use tauri::AppHandle;

use crate::uploader::UploadRecord;

const META_KEY: &str = "db_normalization_v1";
const FEED_SNAPSHOT_META: &str = "feed_snapshot_v1";

const SHELF_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS folders (
    id               TEXT PRIMARY KEY,
    name             TEXT NOT NULL,
    color            TEXT NOT NULL,
    parent_folder_id TEXT REFERENCES folders(id) ON DELETE CASCADE,
    position         INTEGER NOT NULL DEFAULT 0,
    created_at       INTEGER NOT NULL DEFAULT 0,
    updated_at       INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_folders_parent ON folders(parent_folder_id, position);

CREATE TABLE IF NOT EXISTS folder_entries (
    id         TEXT PRIMARY KEY,
    folder_id  TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    log_path   TEXT NOT NULL,
    position   INTEGER NOT NULL DEFAULT 0,
    added_at   INTEGER NOT NULL DEFAULT 0,
    entry_json TEXT NOT NULL,
    UNIQUE(folder_id, log_path)
);
CREATE INDEX IF NOT EXISTS idx_folder_entries_path ON folder_entries(log_path);

CREATE TABLE IF NOT EXISTS feed_items (
    log_path TEXT PRIMARY KEY,
    position INTEGER NOT NULL DEFAULT 0,
    added_at INTEGER NOT NULL DEFAULT 0,
    entry_json TEXT
);
CREATE INDEX IF NOT EXISTS idx_feed_position ON feed_items(position, log_path);

CREATE TABLE IF NOT EXISTS deleted_paths (
    log_path   TEXT PRIMARY KEY,
    created_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS min_fight_skips (
    log_path     TEXT PRIMARY KEY,
    duration_sec REAL,
    limit_sec    REAL,
    created_at   INTEGER NOT NULL DEFAULT 0
);
";

#[derive(Default)]
pub struct ShelfMigrationReport {
    pub migrated: bool,
    pub folders: usize,
    pub folder_entries: usize,
    pub feed_items: usize,
    pub deleted_paths: usize,
    pub min_fight_skips: usize,
}

#[derive(Deserialize)]
struct MinFightFile {
    #[serde(default)]
    paths: Vec<String>,
}

pub(crate) fn ensure_shelf_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SHELF_SCHEMA)?;
    ensure_feed_snapshot_column(conn)
}

/// Existing installs already have `feed_items` without `entry_json`; add it
/// additively so the old schema keeps working until snapshots are backfilled.
fn ensure_feed_snapshot_column(conn: &Connection) -> rusqlite::Result<()> {
    let has_column: i32 = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('feed_items') WHERE name = 'entry_json'",
        [],
        |row| row.get(0),
    )?;
    if has_column == 0 {
        conn.execute("ALTER TABLE feed_items ADD COLUMN entry_json TEXT", [])?;
    }
    Ok(())
}

/// Open the shelf tables only when the one-time migration has completed.
/// Returns `Ok(None)` on an older install so callers can fall back to JSON.
fn shelf_connection(app: &AppHandle) -> Result<Option<Connection>, String> {
    let conn = crate::db::open_db(app).map_err(|e| e.to_string())?;
    ensure_shelf_tables(&conn).map_err(|e| e.to_string())?;
    let marker: Option<String> = conn
        .query_row(
            "SELECT value FROM history_meta WHERE key = ?1",
            params![META_KEY],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if marker.as_deref() != Some("1") {
        return Ok(None);
    }
    Ok(Some(conn))
}

/// Read the deleted-path suppression set from SQLite.
/// `Ok(None)` means the migration has not run and the caller should use JSON.
pub fn load_deleted_paths_db(app: &AppHandle) -> Result<Option<HashSet<String>>, String> {
    let Some(conn) = shelf_connection(app)? else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare("SELECT log_path FROM deleted_paths")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = HashSet::new();
    for row in rows {
        let path = row.map_err(|e| e.to_string())?;
        out.insert(crate::config::normalize_path(&path));
    }
    Ok(Some(out))
}

/// Replace the deleted-path suppression set in SQLite.
/// `Ok(None)` means the migration has not run; the caller should use JSON.
fn write_deleted_paths_tx(
    tx: &rusqlite::Transaction<'_>,
    paths: &HashSet<String>,
) -> Result<(), String> {
    tx.execute("DELETE FROM deleted_paths", [])
        .map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare("INSERT INTO deleted_paths (log_path, created_at) VALUES (?1, 0)")
            .map_err(|e| e.to_string())?;
        for path in paths {
            stmt.execute(params![crate::config::normalize_path(path)])
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Replace the deleted-path suppression set in SQLite.
/// `Ok(None)` means the migration has not run; the caller should use JSON.
pub fn save_deleted_paths_conn(
    conn: &mut rusqlite::Connection,
    paths: &HashSet<String>,
) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    write_deleted_paths_tx(&tx, paths)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

/// Replace all four shelf stores in one transaction.
/// `Ok(None)` means the migration has not run; the caller should use JSON.
pub fn replace_all_shelf_conn(
    conn: &mut rusqlite::Connection,
    sessions: &[crate::config::SavedSession],
    feed: &[FeedEntryPayload],
    deleted: &HashSet<String>,
    min_fight_skips: &[MinFightSkipRecord],
) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    write_sessions_tx(&tx, sessions)?;
    write_feed_entries_tx(&tx, feed)?;
    write_deleted_paths_tx(&tx, deleted)?;
    write_min_fight_skips_tx(&tx, min_fight_skips)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

/// Replace the deleted-path suppression set in SQLite.
/// `Ok(None)` means the migration has not run; the caller should use JSON.
pub fn save_deleted_paths_db(
    app: &AppHandle,
    paths: &HashSet<String>,
) -> Result<Option<()>, String> {
    let Some(mut conn) = shelf_connection(app)? else {
        return Ok(None);
    };
    save_deleted_paths_conn(&mut conn, paths)?;
    Ok(Some(()))
}

/// One min-fight skip entry with the values captured when the log was skipped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MinFightSkipRecord {
    pub path: String,
    pub duration_sec: Option<f64>,
    pub limit_sec: Option<f64>,
}

/// Read min-fight skip entries, including their stored duration and limit.
pub fn load_min_fight_skips_conn(
    conn: &rusqlite::Connection,
) -> Result<Vec<MinFightSkipRecord>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT log_path, duration_sec, limit_sec FROM min_fight_skips ORDER BY log_path",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok(MinFightSkipRecord {
                path: row.get(0)?,
                duration_sec: row.get(1)?,
                limit_sec: row.get(2)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// Read min-fight skip entries with metadata, or `None` when SQLite is unused.
pub fn load_min_fight_skip_records_db(
    app: &AppHandle,
) -> Result<Option<Vec<MinFightSkipRecord>>, String> {
    let Some(conn) = shelf_connection(app)? else {
        return Ok(None);
    };
    Ok(Some(load_min_fight_skips_conn(&conn)?))
}

/// Replace the min-fight skip list in SQLite, preserving duration and limit.
/// `Ok(None)` means the migration has not run; the caller should use JSON.
fn write_min_fight_skips_tx(
    tx: &rusqlite::Transaction<'_>,
    records: &[MinFightSkipRecord],
) -> Result<(), String> {
    tx.execute("DELETE FROM min_fight_skips", [])
        .map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO min_fight_skips (log_path, duration_sec, limit_sec, created_at)
                 VALUES (?1, ?2, ?3, 0)",
            )
            .map_err(|e| e.to_string())?;
        for record in records {
            stmt.execute(rusqlite::params![
                crate::config::normalize_path(&record.path),
                record.duration_sec,
                record.limit_sec,
            ])
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Replace the min-fight skip list in SQLite, preserving duration and limit.
/// `Ok(None)` means the migration has not run; the caller should use JSON.
pub fn save_min_fight_skips_conn(
    conn: &mut rusqlite::Connection,
    records: &[MinFightSkipRecord],
) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    write_min_fight_skips_tx(&tx, records)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

/// Replace the min-fight skip list in SQLite, preserving duration and limit.
/// `Ok(None)` means the migration has not run; the caller should use JSON.
pub fn save_min_fight_skips_db(
    app: &AppHandle,
    records: &[MinFightSkipRecord],
) -> Result<Option<()>, String> {
    let Some(mut conn) = shelf_connection(app)? else {
        return Ok(None);
    };
    save_min_fight_skips_conn(&mut conn, records)?;
    Ok(Some(()))
}

/// Read the Upload Feed order from SQLite.
/// `Ok(None)` means the migration has not run and the caller should use JSON.
pub fn load_feed_db(app: &AppHandle) -> Result<Option<Vec<String>>, String> {
    let Some(conn) = shelf_connection(app)? else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare("SELECT log_path FROM feed_items ORDER BY position, log_path")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for row in rows {
        let path = row.map_err(|e| e.to_string())?;
        let normalized = crate::config::normalize_path(&path);
        if seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    }
    Ok(Some(out))
}

/// Replace the Upload Feed order in SQLite.
/// `Ok(None)` means the migration has not run; the caller should use JSON.
pub fn save_feed_db(app: &AppHandle, paths: &[String]) -> Result<Option<()>, String> {
    let Some(mut conn) = shelf_connection(app)? else {
        return Ok(None);
    };
    let mut seen = HashSet::new();
    let mut ordered: Vec<String> = Vec::new();
    for path in paths {
        let normalized = crate::config::normalize_path(path);
        if seen.insert(normalized.clone()) {
            ordered.push(normalized);
        }
    }

    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM feed_items", [])
        .map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare("INSERT INTO feed_items (log_path, position, added_at) VALUES (?1, ?2, 0)")
            .map_err(|e| e.to_string())?;
        for (position, path) in ordered.iter().enumerate() {
            stmt.execute(params![path, position as i64])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(Some(()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedEntryPayload {
    pub file_path: String,
    #[serde(default)]
    pub record: Option<UploadRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedEntry {
    pub file_path: String,
    #[serde(default)]
    pub record: Option<UploadRecord>,
}

/// Read Feed rows with their stored snapshots. A row with no/invalid snapshot
/// is returned with `record: None` so the UI can show an explicit missing
/// entry instead of silently dropping the log from the Feed.
fn load_feed_entries_conn(conn: &Connection) -> Result<Vec<FeedEntry>, String> {
    let mut stmt = conn
        .prepare("SELECT log_path, entry_json FROM feed_items ORDER BY position, log_path")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            let path = row.get::<_, String>(0)?;
            let entry_json: Option<String> = row.get(1)?;
            let record = entry_json
                .as_deref()
                .and_then(|json| serde_json::from_str::<UploadRecord>(json).ok());
            Ok(FeedEntry {
                file_path: crate::config::normalize_path(&path),
                record,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for row in rows {
        let entry = row.map_err(|e| e.to_string())?;
        if seen.insert(entry.file_path.clone()) {
            out.push(entry);
        }
    }
    Ok(out)
}

pub fn load_feed_entries_db(app: &AppHandle) -> Result<Option<Vec<FeedEntry>>, String> {
    let Some(conn) = shelf_connection(app)? else {
        return Ok(None);
    };
    Ok(Some(load_feed_entries_conn(&conn)?))
}

/// Replace the Feed with ordered snapshots. Keeps the old path-only behavior
/// available via `save_feed_db`; this is the new source of truth.
fn write_feed_entries_tx(
    tx: &rusqlite::Transaction<'_>,
    entries: &[FeedEntryPayload],
) -> Result<(), String> {
    let mut seen = HashSet::new();
    let mut ordered: Vec<&FeedEntryPayload> = Vec::new();
    for entry in entries {
        let path = crate::config::normalize_path(&entry.file_path);
        if seen.insert(path.clone()) {
            ordered.push(entry);
        }
    }
    ordered.truncate(500);

    tx.execute("DELETE FROM feed_items", [])
        .map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO feed_items (log_path, position, added_at, entry_json)
                 VALUES (?1, ?2, 0, ?3)",
            )
            .map_err(|e| e.to_string())?;
        for (position, entry) in ordered.iter().enumerate() {
            let record_json = match &entry.record {
                Some(record) => Some(
                    serde_json::to_string(record)
                        .map_err(|e| format!("serialize feed snapshot: {e}"))?,
                ),
                None => None,
            };
            stmt.execute(params![
                crate::config::normalize_path(&entry.file_path),
                position as i64,
                record_json
            ])
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Replace the Feed with ordered snapshots. Keeps the old path-only behavior
/// available via `save_feed_db`; this is the new source of truth.
fn save_feed_entries_conn(
    conn: &mut Connection,
    entries: &[FeedEntryPayload],
) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    write_feed_entries_tx(&tx, entries)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn save_feed_entries_db(
    app: &AppHandle,
    entries: &[FeedEntryPayload],
) -> Result<Option<()>, String> {
    let Some(mut conn) = shelf_connection(app)? else {
        return Ok(None);
    };
    save_feed_entries_conn(&mut conn, entries)?;
    Ok(Some(()))
}

/// Backfill feed snapshots from History once. Existing rows with a snapshot are
/// untouched; corrupt JSON stays NULL and is treated as missing by the UI.
pub fn ensure_feed_snapshots(app: &AppHandle) -> Result<(usize, usize), String> {
    let mut conn = crate::db::open_db(app).map_err(|e| e.to_string())?;
    ensure_shelf_tables(&conn).map_err(|e| e.to_string())?;

    let history = crate::config::load_history(app);
    let by_path: HashMap<String, UploadRecord> = history
        .into_iter()
        .map(|record| (crate::config::normalize_path(&record.file_path), record))
        .collect();

    let rows: Vec<(String, Option<String>)> = {
        let mut stmt = conn
            .prepare("SELECT log_path, entry_json FROM feed_items ORDER BY position, log_path")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };

    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut updated = 0usize;
    let mut missing = 0usize;
    for (path, existing) in rows {
        if existing.is_some() {
            continue;
        }
        match by_path.get(&crate::config::normalize_path(&path)) {
            Some(record) => {
                let json = serde_json::to_string(record)
                    .map_err(|e| format!("serialize feed snapshot: {e}"))?;
                tx.execute(
                    "UPDATE feed_items SET entry_json = ?1 WHERE log_path = ?2",
                    params![json, path],
                )
                .map_err(|e| e.to_string())?;
                updated += 1;
            }
            None => {
                tx.execute(
                    "UPDATE feed_items SET entry_json = NULL WHERE log_path = ?1",
                    params![path],
                )
                .map_err(|e| e.to_string())?;
                missing += 1;
            }
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO history_meta (key, value) VALUES (?1, ?2)",
        params![FEED_SNAPSHOT_META, "1"],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok((updated, missing))
}

/// Whether the one-time shelf backfill has committed its marker.
pub fn shelf_is_migrated(app: &AppHandle) -> Result<bool, String> {
    let conn = crate::db::open_db(app).map_err(|e| e.to_string())?;
    ensure_shelf_tables(&conn).map_err(|e| e.to_string())?;
    let marker: Option<String> = conn
        .query_row(
            "SELECT value FROM history_meta WHERE key = ?1",
            params![META_KEY],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(marker.as_deref() == Some("1"))
}

struct FolderRow {
    id: String,
    name: String,
    color: String,
    parent_folder_id: Option<String>,
}

/// Load the Folder/Subfolder store from SQLite.
/// `Ok(None)` means the migration has not run and the caller should use JSON.
pub(crate) fn load_sessions_conn(conn: &Connection) -> Result<Vec<crate::config::SavedSession>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, name, color, parent_folder_id, position
             FROM folders
             ORDER BY (parent_folder_id IS NOT NULL), parent_folder_id, position, name",
        )
        .map_err(|e| e.to_string())?;
    let folder_rows = stmt
        .query_map([], |row| {
            Ok(FolderRow {
                id: row.get(0)?,
                name: row.get(1)?,
                color: row.get(2)?,
                parent_folder_id: row.get(3)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let folders: Vec<FolderRow> = folder_rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    let mut stmt = conn
        .prepare(
            "SELECT folder_id, log_path, position, entry_json
             FROM folder_entries
             ORDER BY folder_id, position, rowid",
        )
        .map_err(|e| e.to_string())?;
    let entry_rows = stmt
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(3)?)))
        .map_err(|e| e.to_string())?;
    let mut entries: HashMap<String, Vec<crate::uploader::UploadRecord>> = HashMap::new();
    for row in entry_rows {
        let (folder_id, entry_json) = row.map_err(|e| e.to_string())?;
        let log: crate::uploader::UploadRecord = serde_json::from_str(&entry_json)
            .map_err(|e| format!("deserialize folder entry for {folder_id}: {e}"))?;
        entries.entry(folder_id).or_default().push(log);
    }

    let known_folders: HashSet<&str> = folders.iter().map(|f| f.id.as_str()).collect();
    for folder_id in entries.keys() {
        if !known_folders.contains(folder_id.as_str()) {
            return Err(format!("folder entry references missing folder {folder_id}"));
        }
    }

    let mut sessions: Vec<crate::config::SavedSession> = folders
        .iter()
        .filter(|f| f.parent_folder_id.is_none())
        .map(|f| crate::config::SavedSession {
            id: f.id.clone(),
            name: f.name.clone(),
            color: f.color.clone(),
            logs: entries.remove(&f.id).unwrap_or_default(),
            subfolders: Some(Vec::new()),
        })
        .collect();

    let positions: HashMap<String, usize> = sessions
        .iter()
        .enumerate()
        .map(|(index, session)| (session.id.clone(), index))
        .collect();

    for folder in folders.iter().filter(|f| f.parent_folder_id.is_some()) {
        let parent_id = folder
            .parent_folder_id
            .as_ref()
            .ok_or_else(|| format!("subfolder {} has no parent", folder.id))?;
        let parent_index = *positions.get(parent_id).ok_or_else(|| {
            format!("subfolder {} references missing parent {parent_id}", folder.id)
        })?;
        let subfolder = crate::config::SavedSubFolder {
            id: folder.id.clone(),
            name: folder.name.clone(),
            color: folder.color.clone(),
            logs: entries.remove(&folder.id).unwrap_or_default(),
        };
        sessions[parent_index]
            .subfolders
            .as_mut()
            .expect("root session has subfolders")
            .push(subfolder);
    }

    Ok(sessions)
}

pub fn load_sessions_db(
    app: &AppHandle,
) -> Result<Option<Vec<crate::config::SavedSession>>, String> {
    let Some(conn) = shelf_connection(app)? else {
        return Ok(None);
    };
    Ok(Some(load_sessions_conn(&conn)?))
}

fn write_sessions_tx(
    tx: &rusqlite::Transaction<'_>,
    sessions: &[crate::config::SavedSession],
) -> Result<(), String> {
    // Folder entries must go first when foreign keys are enabled; deleting the
    // folders directly would leave orphan entries otherwise.
    tx.execute("DELETE FROM folder_entries", [])
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM folders", [])
        .map_err(|e| e.to_string())?;

    for (folder_position, session) in sessions.iter().enumerate() {
        insert_folder_row(
            tx,
            &session.id,
            &session.name,
            &session.color,
            None,
            folder_position,
        )?;
        for (sub_position, subfolder) in session.subfolders.iter().flatten().enumerate() {
            insert_folder_row(
                tx,
                &subfolder.id,
                &subfolder.name,
                &subfolder.color,
                Some(&session.id),
                sub_position,
            )?;
            insert_folder_entries(tx, &subfolder.id, &subfolder.logs)?;
        }
        insert_folder_entries(tx, &session.id, &session.logs)?;
    }
    Ok(())
}

pub(crate) fn save_sessions_conn(
    conn: &mut Connection,
    sessions: &[crate::config::SavedSession],
) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    write_sessions_tx(&tx, sessions)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}



fn insert_folder_row(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    name: &str,
    color: &str,
    parent_folder_id: Option<&str>,
    position: usize,
) -> Result<(), String> {
    tx.execute(
        "INSERT INTO folders
            (id, name, color, parent_folder_id, position, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, 0)",
        params![id, name, color, parent_folder_id, position as i64],
    )
    .map_err(|e| format!("insert folder: {e}"))?;
    Ok(())
}

fn insert_folder_entries(
    tx: &rusqlite::Transaction<'_>,
    folder_id: &str,
    logs: &[crate::uploader::UploadRecord],
) -> Result<(), String> {
    for (position, log) in logs.iter().enumerate() {
        insert_folder_entry(tx, folder_id, log, position)?;
    }
    Ok(())
}

fn load_min_fight_paths(app: &AppHandle) -> Result<Vec<String>, String> {
    let path = crate::config::get_config_dir(app).join("min_fight_skipped.json");
    let Ok(content) = fs::read_to_string(path) else {
        return Ok(Vec::new());
    };
    let store: MinFightFile =
        serde_json::from_str(&content).map_err(|e| format!("invalid min_fight_skipped.json: {e}"))?;
    Ok(store.paths)
}

fn insert_folder_entry(
    tx: &rusqlite::Transaction<'_>,
    folder_id: &str,
    log: &crate::uploader::UploadRecord,
    position: usize,
) -> Result<(), String> {
    let log_path = crate::config::normalize_path(&log.file_path);
    let id = format!("{folder_id}::{log_path}");
    let entry_json =
        serde_json::to_string(log).map_err(|e| format!("serialize folder log: {e}"))?;
    tx.execute(
        "INSERT OR IGNORE INTO folder_entries
            (id, folder_id, log_path, position, added_at, entry_json)
         VALUES (?1, ?2, ?3, ?4, 0, ?5)",
        params![id, folder_id, log_path, position as i64, entry_json],
    )
    .map_err(|e| format!("insert folder entry: {e}"))?;
    Ok(())
}

fn counts(conn: &Connection) -> rusqlite::Result<ShelfMigrationReport> {
    let count = |table: &str| -> rusqlite::Result<usize> {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        let n: i64 = conn.query_row(&sql, [], |row| row.get(0))?;
        Ok(n as usize)
    };
    Ok(ShelfMigrationReport {
        migrated: false,
        folders: count("folders")?,
        folder_entries: count("folder_entries")?,
        feed_items: count("feed_items")?,
        deleted_paths: count("deleted_paths")?,
        min_fight_skips: count("min_fight_skips")?,
    })
}

/// Copy the legacy shelf stores into SQLite once. Safe to call repeatedly:
/// the meta key prevents a second full copy, and all inserts are idempotent.
pub fn migrate_legacy_shelf_if_needed(app: &AppHandle) -> Result<ShelfMigrationReport, String> {
    let mut conn = crate::db::open_db(app).map_err(|e| e.to_string())?;
    ensure_shelf_tables(&conn).map_err(|e| e.to_string())?;

    let already: Option<String> = conn
        .query_row(
            "SELECT value FROM history_meta WHERE key = ?1",
            params![META_KEY],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    if already.as_deref() == Some("1") {
        let mut report = counts(&conn).map_err(|e| e.to_string())?;
        report.migrated = false;
        return Ok(report);
    }

    let config = crate::config::load_config(app);
    let feed = crate::config::load_feed(app);
    let deleted = crate::config::load_deleted_paths(app);
    let min_fight = load_min_fight_paths(app)?;

    let tx = conn.transaction().map_err(|e| e.to_string())?;

    for (position, session) in config.sessions.iter().enumerate() {
        tx.execute(
            "INSERT OR IGNORE INTO folders
                (id, name, color, parent_folder_id, position, created_at, updated_at)
             VALUES (?1, ?2, ?3, NULL, ?4, 0, 0)",
            params![session.id, session.name, session.color, position as i64],
        )
        .map_err(|e| format!("insert folder: {e}"))?;

        if let Some(subfolders) = session.subfolders.as_deref() {
            for (sub_position, subfolder) in subfolders.iter().enumerate() {
                tx.execute(
                    "INSERT OR IGNORE INTO folders
                        (id, name, color, parent_folder_id, position, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 0, 0)",
                    params![
                        subfolder.id,
                        subfolder.name,
                        subfolder.color,
                        session.id,
                        sub_position as i64
                    ],
                )
                .map_err(|e| format!("insert subfolder: {e}"))?;

                for (log_position, log) in subfolder.logs.iter().enumerate() {
                    insert_folder_entry(&tx, &subfolder.id, log, log_position)?;
                }
            }
        }

        for (log_position, log) in session.logs.iter().enumerate() {
            insert_folder_entry(&tx, &session.id, log, log_position)?;
        }
    }

    for (position, path) in feed.iter().enumerate() {
        tx.execute(
            "INSERT OR IGNORE INTO feed_items (log_path, position, added_at)
             VALUES (?1, ?2, 0)",
            params![crate::config::normalize_path(path), position as i64],
        )
        .map_err(|e| format!("insert feed item: {e}"))?;
    }

    for path in &deleted {
        tx.execute(
            "INSERT OR IGNORE INTO deleted_paths (log_path, created_at)
             VALUES (?1, 0)",
            params![crate::config::normalize_path(path)],
        )
        .map_err(|e| format!("insert deleted path: {e}"))?;
    }

    for path in &min_fight {
        tx.execute(
            "INSERT OR IGNORE INTO min_fight_skips (log_path, created_at)
             VALUES (?1, 0)",
            params![crate::config::normalize_path(path)],
        )
        .map_err(|e| format!("insert min-fight skip: {e}"))?;
    }

    tx.execute(
        "INSERT OR REPLACE INTO history_meta (key, value) VALUES (?1, ?2)",
        params![META_KEY, "1"],
    )
    .map_err(|e| format!("set normalization migration marker: {e}"))?;

    tx.commit().map_err(|e| e.to_string())?;

    let mut report = counts(&conn).map_err(|e| e.to_string())?;
    report.migrated = true;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelf_tables_are_created() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        ensure_shelf_tables(&conn).unwrap();

        for table in [
            "folders",
            "folder_entries",
            "feed_items",
            "deleted_paths",
            "min_fight_skips",
        ] {
            let exists: i32 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(exists, 1, "missing table {table}");
        }
    }

    fn sample_record(name: &str) -> crate::uploader::UploadRecord {
        crate::uploader::UploadRecord {
            file_name: name.to_string(),
            file_path: format!("D:\\Logs\\{name}.zevtc"),
            status: "Completed".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn feed_snapshot_roundtrip_preserves_order_and_record() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        ensure_shelf_tables(&conn).unwrap();
        let mut conn = conn;

        let entries = vec![
            FeedEntryPayload {
                file_path: "D:\\Logs\\Alpha.zevtc".to_string(),
                record: Some(sample_record("Alpha")),
            },
            FeedEntryPayload {
                file_path: "D:\\Logs\\Beta.zevtc".to_string(),
                record: Some(sample_record("Beta")),
            },
        ];
        save_feed_entries_conn(&mut conn, &entries).unwrap();

        let loaded = load_feed_entries_conn(&conn).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].record.as_ref().unwrap().file_name, "Alpha");
        assert_eq!(loaded[1].record.as_ref().unwrap().file_name, "Beta");
        assert_eq!(
            loaded[0].file_path,
            crate::config::normalize_path("D:\\Logs\\Alpha.zevtc")
        );
    }

    #[test]
    fn feed_missing_snapshot_stays_a_row() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        ensure_shelf_tables(&conn).unwrap();
        let mut conn = conn;

        save_feed_entries_conn(
            &mut conn,
            &[FeedEntryPayload {
                file_path: "D:\\Logs\\Gone.zevtc".to_string(),
                record: None,
            }],
        )
        .unwrap();

        let loaded = load_feed_entries_conn(&conn).unwrap();
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0].record.is_none());
        assert_eq!(
            loaded[0].file_path,
            crate::config::normalize_path("D:\\Logs\\Gone.zevtc")
        );
    }

    #[test]
    fn folder_roundtrip_preserves_roots_subs_and_entries() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        ensure_shelf_tables(&conn).unwrap();
        let mut conn = conn;

        let root = crate::config::SavedSession {
            id: "root".to_string(),
            name: "Root".to_string(),
            color: "#ffffff".to_string(),
            logs: vec![sample_record("RootLog")],
            subfolders: Some(vec![crate::config::SavedSubFolder {
                id: "sub".to_string(),
                name: "Sub".to_string(),
                color: "#000000".to_string(),
                logs: vec![sample_record("SubLog")],
            }]),
        };

        save_sessions_conn(&mut conn, &[root]).unwrap();
        let loaded = load_sessions_conn(&conn).unwrap();

        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].logs.len(), 1);
        assert_eq!(loaded[0].logs[0].file_name, "RootLog");
        let subs = loaded[0].subfolders.as_ref().unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].logs.len(), 1);
        assert_eq!(subs[0].logs[0].file_name, "SubLog");
    }

    #[test]
    fn min_fight_skip_records_roundtrip_with_metadata() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        ensure_shelf_tables(&conn).unwrap();
        let mut conn = conn;

        let records = vec![MinFightSkipRecord {
            path: crate::config::normalize_path("D:\\Logs\\Short.zevtc"),
            duration_sec: Some(12.5),
            limit_sec: Some(60.0),
        }];
        save_min_fight_skips_conn(&mut conn, &records).unwrap();

        let loaded = load_min_fight_skips_conn(&conn).unwrap();
        assert_eq!(loaded, records);
    }

    #[test]
    fn replace_all_shelf_conn_writes_all_stores() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        ensure_shelf_tables(&conn).unwrap();
        let mut conn = conn;

        let root = crate::config::SavedSession {
            id: "root".to_string(),
            name: "Root".to_string(),
            color: "#ffffff".to_string(),
            logs: vec![sample_record("RootLog")],
            subfolders: Some(vec![crate::config::SavedSubFolder {
                id: "sub".to_string(),
                name: "Sub".to_string(),
                color: "#000000".to_string(),
                logs: vec![sample_record("SubLog")],
            }]),
        };
        let feed = vec![
            FeedEntryPayload {
                file_path: "D:/Logs/Feed.zevtc".to_string(),
                record: Some(sample_record("Feed")),
            },
            FeedEntryPayload {
                file_path: "D:/Logs/Gone.zevtc".to_string(),
                record: None,
            },
        ];
        let deleted: HashSet<String> = ["D:/Logs/Gone.zevtc"]
            .into_iter()
            .map(|p| crate::config::normalize_path(p))
            .collect();
        let skips = vec![MinFightSkipRecord {
            path: crate::config::normalize_path("D:/Logs/Short.zevtc"),
            duration_sec: Some(12.5),
            limit_sec: Some(60.0),
        }];

        replace_all_shelf_conn(&mut conn, &[root], &feed, &deleted, &skips).unwrap();

        let sessions = load_sessions_conn(&conn).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].logs.len(), 1);
        assert_eq!(sessions[0].subfolders.as_ref().unwrap()[0].logs.len(), 1);

        let loaded_feed = load_feed_entries_conn(&conn).unwrap();
        assert_eq!(loaded_feed.len(), 2);
        assert_eq!(
            loaded_feed.iter().filter(|entry| entry.record.is_some()).count(),
            1
        );
        assert!(loaded_feed.iter().any(|entry| entry.record.is_none()));

        let deleted_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM deleted_paths", [], |row| row.get(0))
            .unwrap();
        assert_eq!(deleted_count, 1);

        let loaded_skips = load_min_fight_skips_conn(&conn).unwrap();
        assert_eq!(loaded_skips, skips);
    }

    #[test]
    fn shelf_saves_do_not_clobber_other_stores() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        ensure_shelf_tables(&conn).unwrap();
        conn.execute("CREATE TABLE sentinel (value TEXT NOT NULL)", []).unwrap();
        conn.execute("INSERT INTO sentinel VALUES ('keep')", []).unwrap();
        let mut conn = conn;

        let root = crate::config::SavedSession {
            id: "root".to_string(),
            name: "Root".to_string(),
            color: "#ffffff".to_string(),
            logs: vec![sample_record("RootLog")],
            subfolders: None,
        };
        save_sessions_conn(&mut conn, &[root]).unwrap();

        let folder_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM folders", [], |row| row.get(0))
            .unwrap();
        assert_eq!(folder_count, 1);

        let feed_entries = vec![FeedEntryPayload {
            file_path: "D:\\Logs\\FeedLog.zevtc".to_string(),
            record: Some(sample_record("FeedLog")),
        }];
        save_feed_entries_conn(&mut conn, &feed_entries).unwrap();

        let feed_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM feed_items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(feed_count, 1);
        assert_eq!(folder_count, 1);

        let sentinel: String = conn
            .query_row("SELECT value FROM sentinel", [], |row| row.get(0))
            .unwrap();
        assert_eq!(sentinel, "keep");

        // Saving a folder replacement must not delete the Feed or unrelated
        // tables, and saving the Feed must not delete folders.
        let root2 = crate::config::SavedSession {
            id: "root2".to_string(),
            name: "Root2".to_string(),
            color: "#ffffff".to_string(),
            logs: vec![sample_record("Root2Log")],
            subfolders: None,
        };
        save_sessions_conn(&mut conn, &[root2]).unwrap();
        assert_eq!(folder_count, 1);
        assert_eq!(feed_count, 1);
        let sentinel2: String = conn
            .query_row("SELECT value FROM sentinel", [], |row| row.get(0))
            .unwrap();
        assert_eq!(sentinel2, "keep");
    }
}

#[cfg(test)]
mod independence_matrix {
    use super::*;
    use crate::config::{SavedSession, SavedSubFolder};

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        ensure_shelf_tables(&conn).unwrap();
        conn
    }

    fn record(path: &str, status: &str) -> crate::uploader::UploadRecord {
        let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
        crate::uploader::UploadRecord {
            file_path: path.to_string(),
            file_name,
            status: status.to_string(),
            ..Default::default()
        }
    }

    fn insert_history(conn: &Connection, records: &[crate::uploader::UploadRecord]) {
            for record in records {
                crate::db::insert_record_pub(conn, record).unwrap();
            }
        }

        fn load_history_from_test(conn: &Connection) -> Vec<crate::uploader::UploadRecord> {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {} FROM history ORDER BY timestamp DESC, file_path DESC",
                    crate::history_filter::HISTORY_COLUMNS
                ))
                .unwrap();
            let rows = stmt
                .query_map([], crate::history_filter::row_to_upload_record)
                .unwrap();
            rows.filter_map(|row| row.ok()).collect()
                }

                fn norm(path: &str) -> String {
                    crate::config::normalize_path(path)
                }

    fn feed_entry(path: &str, record: crate::uploader::UploadRecord) -> FeedEntryPayload {
        FeedEntryPayload {
            file_path: path.to_string(),
            record: Some(record),
        }
    }

    fn root(id: &str, name: &str, logs: Vec<crate::uploader::UploadRecord>) -> SavedSession {
        SavedSession {
            id: id.to_string(),
            name: name.to_string(),
            color: "#ffffff".to_string(),
            logs,
            subfolders: Some(Vec::new()),
        }
    }

    fn subfolder(id: &str, name: &str, logs: Vec<crate::uploader::UploadRecord>) -> SavedSubFolder {
        SavedSubFolder {
            id: id.to_string(),
            name: name.to_string(),
            color: "#000000".to_string(),
            logs,
        }
    }

    fn find_subfolder<'a>(
        session: &'a SavedSession,
        id: &str,
    ) -> &'a SavedSubFolder {
        session
            .subfolders
            .as_ref()
            .expect("root has subfolders")
            .iter()
            .find(|sub| sub.id == id)
            .expect("subfolder should exist")
    }

    #[test]
    fn history_delete_leaves_feed_and_folder_entries_intact() {
        let mut conn = setup_db();
        let a = record("D:/Logs/A.zevtc", "Completed");
        let b = record("D:/Logs/B.zevtc", "Failed");
        insert_history(&conn, &[a.clone(), b.clone()]);

        save_feed_entries_conn(
            &mut conn,
            &[feed_entry(&a.file_path, a.clone()), feed_entry(&b.file_path, b.clone())],
        )
        .unwrap();

        let root = root(
            "root",
            "Root",
            vec![a.clone(), b.clone()],
        );
        let mut root = root;
        root.subfolders = Some(vec![subfolder("sub", "Sub", vec![a.clone()])]);
        save_sessions_conn(&mut conn, &[root]).unwrap();

        assert_eq!(
            crate::history_repo::delete_history_paths(&conn, &[a.file_path.clone()]).unwrap(),
            1
        );

        let feed = load_feed_entries_conn(&conn).unwrap();
        assert_eq!(feed.len(), 2);
        assert!(feed
            .iter()
            .any(|entry| norm(&entry.file_path) == norm(&a.file_path) && entry.record.is_some()));

        let sessions = load_sessions_conn(&conn).unwrap();
        assert_eq!(sessions.len(), 1);
        assert!(sessions[0]
            .logs
            .iter()
            .any(|log| norm(&log.file_path) == norm(&a.file_path)));
        assert!(find_subfolder(&sessions[0], "sub")
            .logs
            .iter()
            .any(|log| norm(&log.file_path) == norm(&a.file_path)));
    }

    #[test]
    fn feed_delete_leaves_history_and_folder_entries_intact() {
        let mut conn = setup_db();
        let a = record("D:/Logs/A.zevtc", "Completed");
        let b = record("D:/Logs/B.zevtc", "Failed");
        insert_history(&conn, &[a.clone(), b.clone()]);

        save_feed_entries_conn(
            &mut conn,
            &[feed_entry(&a.file_path, a.clone()), feed_entry(&b.file_path, b.clone())],
        )
        .unwrap();

        let root = root("root", "Root", vec![a.clone(), b.clone()]);
        save_sessions_conn(&mut conn, &[root]).unwrap();

        // Feed-only delete: drop the entry and persist the remaining snapshot.
        let remaining: Vec<FeedEntryPayload> = load_feed_entries_conn(&conn)
            .unwrap()
            .into_iter()
            .filter(|entry| norm(&entry.file_path) != norm(&a.file_path))
            .map(|entry| FeedEntryPayload {
                file_path: entry.file_path,
                record: entry.record,
            })
            .collect();
        save_feed_entries_conn(&mut conn, &remaining).unwrap();

        let history = load_history_from_test(&conn);
        assert_eq!(history.len(), 2);
        assert!(history
            .iter()
            .any(|log| norm(&log.file_path) == norm(&a.file_path)));

        let sessions = load_sessions_conn(&conn).unwrap();
        assert!(sessions[0]
            .logs
            .iter()
            .any(|log| norm(&log.file_path) == norm(&a.file_path)));

        let feed = load_feed_entries_conn(&conn).unwrap();
        assert_eq!(feed.len(), 1);
        assert_eq!(norm(&feed[0].file_path), norm(&b.file_path));
    }

    #[test]
    fn folder_remove_leaves_history_and_feed_intact() {
        let mut conn = setup_db();
        let a = record("D:/Logs/A.zevtc", "Completed");
        let b = record("D:/Logs/B.zevtc", "Failed");
        insert_history(&conn, &[a.clone(), b.clone()]);

        save_feed_entries_conn(
            &mut conn,
            &[feed_entry(&a.file_path, a.clone()), feed_entry(&b.file_path, b.clone())],
        )
        .unwrap();

        let mut root = root("root", "Root", vec![a.clone(), b.clone()]);
        root.subfolders = Some(vec![subfolder("sub", "Sub", vec![a.clone(), b.clone()])]);
        save_sessions_conn(&mut conn, &[root]).unwrap();

        // Remove one log from a subfolder only.
        let mut sessions = load_sessions_conn(&conn).unwrap();
                let sub = sessions[0]
                    .subfolders
                    .as_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|sub| sub.id == "sub")
                    .expect("subfolder should exist");
                sub.logs.retain(|log| norm(&log.file_path) != norm(&a.file_path));
        save_sessions_conn(&mut conn, &sessions).unwrap();

        let history = load_history_from_test(&conn);
        assert_eq!(history.len(), 2);
        assert!(history
            .iter()
            .any(|log| norm(&log.file_path) == norm(&a.file_path)));

        let feed = load_feed_entries_conn(&conn).unwrap();
        assert_eq!(feed.len(), 2);
        assert!(feed.iter().any(|entry| norm(&entry.file_path) == norm(&a.file_path)));

        let sessions = load_sessions_conn(&conn).unwrap();
        assert!(!find_subfolder(&sessions[0], "sub")
            .logs
            .iter()
            .any(|log| norm(&log.file_path) == norm(&a.file_path)));
        assert!(sessions[0]
            .logs
            .iter()
            .any(|log| norm(&log.file_path) == norm(&a.file_path)));
    }

    #[test]
    fn folder_delete_moves_entries_to_root_but_leaves_history_and_feed_intact() {
        let mut conn = setup_db();
        let a = record("D:/Logs/A.zevtc", "Completed");
        let b = record("D:/Logs/B.zevtc", "Failed");
        insert_history(&conn, &[a.clone(), b.clone()]);

        save_feed_entries_conn(
            &mut conn,
            &[feed_entry(&a.file_path, a.clone()), feed_entry(&b.file_path, b.clone())],
        )
        .unwrap();

        let mut root = root("root", "Root", vec![b.clone()]);
        root.subfolders = Some(vec![subfolder("sub", "Sub", vec![a.clone(), b.clone()])]);
        save_sessions_conn(&mut conn, &[root]).unwrap();

        // Delete the subfolder: the UI moves its logs to the root, then saves.
        let mut sessions = load_sessions_conn(&conn).unwrap();
        let sub = find_subfolder(&mut sessions[0], "sub").clone();
        sessions[0]
            .subfolders
            .as_mut()
            .unwrap()
            .retain(|candidate| candidate.id != "sub");
        for log in sub.logs {
            if !sessions[0].logs.iter().any(|existing| existing.file_path == log.file_path) {
                sessions[0].logs.push(log);
            }
        }
        save_sessions_conn(&mut conn, &sessions).unwrap();

        let sessions = load_sessions_conn(&conn).unwrap();
        assert_eq!(sessions.len(), 1);
        assert!(sessions[0].subfolders.as_ref().unwrap().is_empty());
        assert_eq!(sessions[0].logs.len(), 2);
        assert!(sessions[0]
            .logs
            .iter()
            .any(|log| norm(&log.file_path) == norm(&a.file_path)));

        let history = load_history_from_test(&conn);
        assert_eq!(history.len(), 2);
        assert!(history
            .iter()
            .any(|log| norm(&log.file_path) == norm(&a.file_path)));

        let feed = load_feed_entries_conn(&conn).unwrap();
        assert_eq!(feed.len(), 2);
        assert!(feed.iter().any(|entry| norm(&entry.file_path) == norm(&a.file_path)));
    }

    #[test]
    fn rename_or_move_folder_leaves_history_and_feed_intact() {
        let mut conn = setup_db();
        let a = record("D:/Logs/A.zevtc", "Completed");
        let b = record("D:/Logs/B.zevtc", "Failed");
        insert_history(&conn, &[a.clone(), b.clone()]);

        save_feed_entries_conn(
            &mut conn,
            &[feed_entry(&a.file_path, a.clone()), feed_entry(&b.file_path, b.clone())],
        )
        .unwrap();

        let mut root = root("root", "Root", vec![a.clone()]);
        root.subfolders = Some(vec![subfolder("sub", "Old Name", vec![b.clone()])]);
        save_sessions_conn(&mut conn, &[root]).unwrap();

        let mut sessions = load_sessions_conn(&conn).unwrap();
        let sub = find_subfolder(&mut sessions[0], "sub");
        assert_eq!(sub.name, "Old Name");
        // Rename the folder.
        sessions[0].subfolders.as_mut().unwrap()[0].name = "New Name".to_string();
        // Move A from root into the subfolder.
        sessions[0]
            .logs
            .retain(|log| norm(&log.file_path) != norm(&a.file_path));
        sessions[0].subfolders.as_mut().unwrap()[0]
            .logs
            .push(a.clone());
        save_sessions_conn(&mut conn, &sessions).unwrap();

        let history = load_history_from_test(&conn);
        assert_eq!(history.len(), 2);
        assert!(history
            .iter()
            .any(|log| norm(&log.file_path) == norm(&a.file_path)));
        assert!(history
            .iter()
            .any(|log| norm(&log.file_path) == norm(&b.file_path)));

        let feed = load_feed_entries_conn(&conn).unwrap();
        assert_eq!(feed.len(), 2);
        assert!(feed.iter().any(|entry| norm(&entry.file_path) == norm(&a.file_path)));
        assert!(feed.iter().any(|entry| norm(&entry.file_path) == norm(&b.file_path)));

        let sessions = load_sessions_conn(&conn).unwrap();
        assert_eq!(sessions[0].subfolders.as_ref().unwrap()[0].name, "New Name");
        assert!(sessions[0].logs.is_empty());
        let sub = find_subfolder(&sessions[0], "sub");
        assert_eq!(sub.logs.len(), 2);
        assert!(sub.logs.iter().any(|log| norm(&log.file_path) == norm(&a.file_path)));
        assert!(sub.logs.iter().any(|log| norm(&log.file_path) == norm(&b.file_path)));
    }

    #[test]
    fn reupload_updates_history_but_not_feed_or_folder() {
        let mut conn = setup_db();
        let a = record("D:/Logs/A.zevtc", "Completed");
        insert_history(&conn, &[a.clone()]);

        save_feed_entries_conn(&mut conn, &[feed_entry(&a.file_path, a.clone())]).unwrap();

        let root = root("root", "Root", vec![a.clone()]);
        save_sessions_conn(&mut conn, &[root]).unwrap();

        // Re-upload replaces the History row with a newer rank.
        let mut newer = a.clone();
        newer.vl_rank = Some(vec!["VL Rank 1".to_string()]);
        crate::history_repo::upsert_history_record(&conn, &newer).unwrap();

        let history = load_history_from_test(&conn);
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].vl_rank, Some(vec!["VL Rank 1".to_string()]));

        let feed = load_feed_entries_conn(&conn).unwrap();
        assert_eq!(feed.len(), 1);
        assert_eq!(feed[0].record.as_ref().unwrap().vl_rank, None);

        let sessions = load_sessions_conn(&conn).unwrap();
        assert_eq!(sessions[0].logs.len(), 1);
        assert_eq!(sessions[0].logs[0].vl_rank, None);
    }

    #[test]
    fn migration_preserves_orphan_folder_entry_without_history() {
        let mut conn = setup_db();
        let a = record("D:/Logs/A.zevtc", "Completed");
        let orphan = record("D:/Logs/Orphan.zevtc", "Completed");
        insert_history(&conn, &[a.clone()]);

        let root = root("root", "Root", vec![a.clone()]);
        let mut root = root;
        root.subfolders = Some(vec![subfolder("sub", "Sub", vec![orphan.clone()])]);
        save_sessions_conn(&mut conn, &[root]).unwrap();

        let sessions = load_sessions_conn(&conn).unwrap();
        assert_eq!(sessions.len(), 1);
        let sub = find_subfolder(&sessions[0], "sub");
        assert_eq!(sub.logs.len(), 1);
        assert_eq!(sub.logs[0].file_path, orphan.file_path);
        assert_eq!(sub.logs[0].status, "Completed");
    }
}
