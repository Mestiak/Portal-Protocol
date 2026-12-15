// One-time shadow migration for the normalized shelf stores.
//
// This copies the current folder/subfolder records, feed order, deleted-path
// suppression list, and min-fight skip list into SQLite tables. The app keeps
// reading/writing the legacy JSON until the UI/backend switch is complete.
// Nothing here deletes or rewrites the old JSON.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use std::collections::HashSet;
use std::fs;
use tauri::AppHandle;

const META_KEY: &str = "db_normalization_v1";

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
    added_at INTEGER NOT NULL DEFAULT 0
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

fn ensure_shelf_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SHELF_SCHEMA)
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
pub fn save_deleted_paths_db(
    app: &AppHandle,
    paths: &HashSet<String>,
) -> Result<Option<()>, String> {
    let Some(mut conn) = shelf_connection(app)? else {
        return Ok(None);
    };
    let tx = conn.transaction().map_err(|e| e.to_string())?;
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
    tx.commit().map_err(|e| e.to_string())?;
    Ok(Some(()))
}

/// Read the min-fight skip list from SQLite.
/// `Ok(None)` means the migration has not run and the caller should use JSON.
pub fn load_min_fight_skips_db(app: &AppHandle) -> Result<Option<Vec<String>>, String> {
    let Some(conn) = shelf_connection(app)? else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare("SELECT log_path FROM min_fight_skips ORDER BY log_path")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(Some(out))
}

/// Replace the min-fight skip list in SQLite.
/// `Ok(None)` means the migration has not run; the caller should use JSON.
pub fn save_min_fight_skips_db(
    app: &AppHandle,
    paths: &[String],
) -> Result<Option<()>, String> {
    let Some(mut conn) = shelf_connection(app)? else {
        return Ok(None);
    };
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM min_fight_skips", [])
        .map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare("INSERT INTO min_fight_skips (log_path, created_at) VALUES (?1, 0)")
            .map_err(|e| e.to_string())?;
        for path in paths {
            stmt.execute(params![crate::config::normalize_path(path)])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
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
}