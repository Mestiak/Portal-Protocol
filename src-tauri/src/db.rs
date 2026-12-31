// Portal Protocol - SQLite history storage.
//
// Owns all SQLite access for upload history. Provides open_db() and init_schema()
// used at startup. Reader/writer call sites migrate here over time; until then
// the legacy JSON path remains the source of truth.

use rusqlite::{Connection, OptionalExtension, Result};
use std::collections::HashSet;
use std::path::PathBuf;
use tauri::AppHandle;
use tauri::Emitter;
use tauri::Manager;
use std::sync::OnceLock;

static LAST_MIGRATION_COUNT: OnceLock<usize> = OnceLock::new();

pub fn set_last_migration_count(n: usize) {
    let _ = LAST_MIGRATION_COUNT.set(n);
}

pub fn last_migration_count() -> usize {
    LAST_MIGRATION_COUNT.get().copied().unwrap_or(0)
}

/// Returns the path to the SQLite history database.
pub fn get_db_path(app: &AppHandle) -> PathBuf {
    let mut dir = app
        .path()
        .app_config_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    let _ = std::fs::create_dir_all(&dir);
    dir.push("history.db");
    dir
}

/// Open (or create) the history database and apply the schema.
/// Uses WAL mode so reads never block writes (no UI freeze).
pub fn open_db(app: &AppHandle) -> Result<Connection, String> {
    let path = get_db_path(app);
    let conn = Connection::open(&path).map_err(|e| e.to_string())?;

    // WAL = writes go to a sidecar file; reads see a consistent snapshot.
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )
    .map_err(|e| e.to_string())?;

    init_schema(&conn).map_err(|e| e.to_string())?;
    Ok(conn)
}

/// Add a column to an existing table if it is not already present.
/// SQLite has no ADD COLUMN IF NOT EXISTS, so this keeps old databases working
/// when new provenance fields are introduced.
fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), rusqlite::Error> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let exists = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(|r| r.ok())
        .any(|name| name == column);
    drop(stmt);
    if !exists {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
            [],
        )?;
    }
    Ok(())
}

/// Create the history table + indexes if they don't exist yet.
pub fn init_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS history (
            file_path        TEXT PRIMARY KEY,
            file_name        TEXT NOT NULL,
            timestamp        TEXT,
            status           TEXT,
            stage            TEXT,
            url              TEXT,
            boss_name        TEXT,
            success          INTEGER,
            duration         REAL,
            is_cm            INTEGER,
            cm_verified      INTEGER,
            is_lcm           INTEGER,
            is_quick_play    INTEGER,
            num_players      INTEGER,
            players          TEXT,
            error_msg        TEXT,
            boss_hp_left     REAL,
            ca_arms          TEXT,
            twin_largos      TEXT,
            eyes             TEXT,
            voice_claw       TEXT,
            aetherblade      TEXT,
            old_lions_court  TEXT,
            diagnostics      TEXT,
            is_convergence   INTEGER,
            kaineng_phases   TEXT,
            ura_health_regen TEXT,
            is_wvw           INTEGER,
            wvw_enemy_count  INTEGER,
            recorded_account TEXT,
            recorded_at      TEXT,
            boss_duration    REAL,
            group_dps        REAL,
            is_story         INTEGER,
            map_id           INTEGER,
            notes            TEXT,
            wingman_status   TEXT,
            wingman_account  TEXT,
            discord_pending  INTEGER,
            ei_done          INTEGER,
            upload_done      INTEGER,
            vl_rank          TEXT,
            boss_icon        TEXT,
            instance_name    TEXT,
            bosses_hp        TEXT,
            bosses_phases    TEXT,
                        local_fallback   INTEGER DEFAULT 0,
                        dragonvoid_add_evidence TEXT,
                        cerus_empowered_stacks INTEGER,
                        boss_key         TEXT,
                        encounter_type   TEXT,
                                    is_favorite      INTEGER,
                                    cm_source        TEXT,
                                    lcm_source       TEXT,
                                    qp_source        TEXT
                                );
                    CREATE TABLE IF NOT EXISTS history_meta (key TEXT PRIMARY KEY, value TEXT);

                                CREATE INDEX IF NOT EXISTS idx_history_timestamp ON history(timestamp DESC);
        CREATE INDEX IF NOT EXISTS idx_history_boss      ON history(boss_name);
        CREATE INDEX IF NOT EXISTS idx_history_status    ON history(status);
        CREATE INDEX IF NOT EXISTS idx_history_cm        ON history(is_cm);
        CREATE INDEX IF NOT EXISTS idx_history_favorite  ON history(is_favorite);

        CREATE TABLE IF NOT EXISTS external_logs (
            id            TEXT PRIMARY KEY,
            source        TEXT NOT NULL,
            link_id       TEXT NOT NULL,
            url           TEXT NOT NULL,
            boss_name     TEXT,
            success       INTEGER,
            is_cm         INTEGER,
            is_lcm        INTEGER,
            duration_sec  REAL,
            group_dps     REAL,
            hp_left       REAL,
            num_players   INTEGER,
            players       TEXT,
            notes         TEXT,
            created_at    TEXT NOT NULL,
            last_checked  TEXT,
            UNIQUE(source, link_id)
        );
        CREATE INDEX IF NOT EXISTS idx_external_created ON external_logs(created_at DESC);

        CREATE TABLE IF NOT EXISTS squad_plans (
            id            TEXT PRIMARY KEY,
            name          TEXT NOT NULL,
            kind          TEXT NOT NULL CHECK(kind IN ('folder','roster')),
            parent_id     TEXT REFERENCES squad_plans(id) ON DELETE CASCADE,
            position      INTEGER NOT NULL DEFAULT 0,
            encounter_tag TEXT,
            banner        TEXT,
            subtitle      TEXT,
            accent        TEXT,
            notes         TEXT,
            created_at    INTEGER NOT NULL DEFAULT 0,
            updated_at    INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_squad_parent ON squad_plans(parent_id, position);

        CREATE TABLE IF NOT EXISTS squad_subgroups (
            id       TEXT PRIMARY KEY,
            plan_id  TEXT NOT NULL REFERENCES squad_plans(id) ON DELETE CASCADE,
            position INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_squad_subgroups_plan ON squad_subgroups(plan_id, position);

        CREATE TABLE IF NOT EXISTS squad_slots (
            id            TEXT PRIMARY KEY,
            subgroup_id   TEXT NOT NULL REFERENCES squad_subgroups(id) ON DELETE CASCADE,
            position      INTEGER NOT NULL DEFAULT 0,
            profession_id INTEGER,
            elite_spec_id INTEGER,
            player_name   TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_squad_slots_subgroup ON squad_slots(subgroup_id, position);

        CREATE TABLE IF NOT EXISTS slot_roles (
            slot_id  TEXT NOT NULL REFERENCES squad_slots(id) ON DELETE CASCADE,
            role     TEXT NOT NULL,
            position INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (slot_id, role)
        );"
        )?;
        // Migrate databases created before the mode-provenance columns existed.
                ensure_column(conn, "history", "cm_source", "TEXT")?;
                ensure_column(conn, "history", "lcm_source", "TEXT")?;
                ensure_column(conn, "history", "qp_source", "TEXT")?;
                ensure_column(conn, "history", "boss_key", "TEXT")?;
                ensure_column(conn, "history", "encounter_type", "TEXT")?;

                // One-time backfill for rows created before boss_key/encounter_type.
                let needs_backfill = conn
                    .query_row(
                        "SELECT value FROM history_meta WHERE key = 'history_keys_v2'",
                        [],
                        |row| row.get::<_, String>(0),
                    )
                    .ok()
                    .as_deref() != Some("1");
                if needs_backfill {
                    let changed = crate::history_filter::backfill_history_keys(conn)?;
                    conn.execute(
                        "INSERT OR REPLACE INTO history_meta (key, value) VALUES ('history_keys_v2', ?1)",
                        rusqlite::params![changed.to_string()],
                    )?;
                }

                // Reclassify rows whose derived boss key/type no longer match the
                // current rules (incomplete Fractal list, broad Ura match).
                // The v2 marker makes this a one-time migration.
                let needs_history_reclass = conn
                    .query_row(
                        "SELECT value FROM history_meta WHERE key = 'history_derived_v2'",
                        [],
                        |row| row.get::<_, String>(0),
                    )
                    .ok()
                    .as_deref() != Some("1");
                if needs_history_reclass {
                    crate::history_filter::reclassify_history_derived(conn)?;
                    conn.execute(
                        "INSERT OR REPLACE INTO history_meta (key, value) VALUES ('history_derived_v1', ?1)",
                        rusqlite::params!["1"],
                    )?;
                    conn.execute(
                        "INSERT OR REPLACE INTO history_meta (key, value) VALUES ('history_derived_v2', ?1)",
                        rusqlite::params!["1"],
                    )?;
                }

                Ok(())
            }

/// Quick helper: does the DB file already exist on disk?
pub fn db_exists(app: &AppHandle) -> bool {
    get_db_path(app).exists()
}

/// Returns the path to the legacy history.json file.
pub fn get_json_path(app: &AppHandle) -> PathBuf {
    let mut dir = app
        .path()
        .app_config_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    let _ = std::fs::create_dir_all(&dir);
    dir.push("history.json");
    dir
}

const HISTORY_JSON_IMPORTED_META: &str = "history_json_imported_v1";

/// Whether the one-time history.json import has committed. The marker is written
/// in the same transaction as the imported rows, so a failed import stays visible
/// and can be retried without touching rows that already exist.
pub fn history_json_imported_conn(conn: &Connection) -> rusqlite::Result<bool> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM history_meta WHERE key = ?1",
            rusqlite::params![HISTORY_JSON_IMPORTED_META],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.as_deref() == Some("1"))
}

/// Legacy JSON is only imported into an empty/new database. A non-empty
/// history.db from an older version is authoritative and must not be merged
/// with the JSON rollback copy (which may contain deleted rows).
fn legacy_json_can_be_imported(existing_rows: i64) -> bool {
    existing_rows == 0
}

/// Import history.json rows that are not already in history.db. Existing rows are
/// never replaced, so a retry after a crash cannot overwrite newer uploads.
/// Returns the number of rows inserted.
///
/// Internal helper: the one-time wrapper checks that history.db is empty before
/// calling this. A non-empty database is authoritative and must not be merged
/// with the JSON rollback copy.
fn migrate_history_json_records(
    conn: &mut Connection,
    records: &[crate::uploader::UploadRecord],
) -> Result<usize, String> {
    if history_json_imported_conn(conn).map_err(|e| e.to_string())? {
        return Ok(0);
    }

    let mut existing: HashSet<String> = {
        let mut stmt = conn
            .prepare("SELECT file_path FROM history")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<HashSet<_>>>()
            .map_err(|e| e.to_string())?
    };

    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut inserted = 0usize;
    for record in records {
        if existing.insert(record.file_path.clone()) {
            insert_record_pub(&tx, record).map_err(|e| e.to_string())?;
            inserted += 1;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO history_meta (key, value) VALUES (?1, ?2)",
        rusqlite::params![HISTORY_JSON_IMPORTED_META, "1"],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(inserted)
}

/// One-time migration: if history.json exists and the JSON import has not
/// committed, import every row that is not already in history.db in a single
/// transaction, then rename the JSON to .bak only after the commit succeeds.
/// Emits "history-migration" events so the UI can show progress. Returns the
/// number of rows inserted (0 when the JSON was already imported, the database
/// already has rows, or the JSON has no rows).
pub fn migrate_from_json_if_needed(app: &AppHandle) -> Result<usize, String> {
    let json_path = get_json_path(app);

    // Nothing to import on a fresh install, a successful migration, or an
    // existing database that already has history.
    if !json_path.exists() {
        return Ok(0);
    }

    let mut conn = open_db(app)?;
    if history_json_imported_conn(&conn).map_err(|e| e.to_string())? {
        return Ok(0);
    }

    // history.db already has rows from an older version. It is authoritative;
    // the legacy JSON is a rollback copy and may contain rows that were
    // deliberately deleted, so do not merge them in.
    let existing_rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM history", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if !legacy_json_can_be_imported(existing_rows) {
        return Ok(0);
    }

    let content = std::fs::read_to_string(&json_path).map_err(|e| e.to_string())?;
    let records: Vec<crate::uploader::UploadRecord> =
        serde_json::from_str(&content).map_err(|e| e.to_string())?;
    let total = records.len();

    let _ = app.clone().emit(
        "history-migration",
        serde_json::json!({
            "stage": "start",
            "total": total,
            "message": format!("Migrating {total} logs into the new database…")
        }),
    );

    let inserted = migrate_history_json_records(&mut conn, &records)?;

    // Rename JSON to .bak only after a successful commit (rollback safety).
    // If a backup already exists, leave history.json in place: the database is
    // authoritative and the marker is set, so a later launch will not re-import.
    let bak_path = json_path.with_extension("json.bak");
    if json_path.exists() {
        match std::fs::rename(&json_path, &bak_path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                eprintln!(
                    "[history] Could not replace {} (exists: {e}); history.json remains as a rollback copy.",
                    bak_path.display()
                );
            }
            Err(e) => eprintln!(
                "[history] Could not rename history.json to .bak: {e}; history.db is authoritative."
            ),
        }
    }

    let _ = app.clone().emit(
        "history-migration",
        serde_json::json!({
            "stage": "done",
            "total": total,
            "inserted": inserted,
            "message": format!("Migration complete — {inserted} new logs imported.")
        }),
    );

    crate::db::set_last_migration_count(inserted);
    Ok(inserted)
}

/// Insert one UploadRecord into the history table.
pub fn insert_record_pub(conn: &Connection, r: &crate::uploader::UploadRecord) -> Result<(), rusqlite::Error> {
    conn.execute(
        "INSERT OR REPLACE INTO history (
            file_path, file_name, timestamp, status, stage, url, boss_name, success,
            duration, is_cm, cm_verified, is_lcm, is_quick_play, num_players, players,
            error_msg, boss_hp_left, ca_arms, twin_largos, eyes, voice_claw, aetherblade,
            old_lions_court, diagnostics, is_convergence, kaineng_phases, ura_health_regen,
            is_wvw, wvw_enemy_count, recorded_account, recorded_at, boss_duration, group_dps,
            is_story, map_id, notes, wingman_status, wingman_account, discord_pending,
            ei_done, upload_done, vl_rank, boss_icon, instance_name, bosses_hp,
            bosses_phases, local_fallback, dragonvoid_add_evidence, cerus_empowered_stacks,
                        boss_key, encounter_type,
                        is_favorite, cm_source, lcm_source, qp_source
                                ) VALUES (
                        ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,
                        ?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36,?37,?38,
                        ?39,?40,?41,?42,?43,?44,?45,?46,?47,?48,?49,?50,?51,?52,?53,?54,?55
                    )",
        rusqlite::params![
            r.file_path,
            r.file_name,
            r.timestamp,
            r.status,
            r.stage,
            r.url,
            r.boss_name,
            r.success.map(|b| b as i64),
            r.duration,
            r.is_cm.map(|b| b as i64),
            r.cm_verified.map(|b| b as i64),
            r.is_lcm.map(|b| b as i64),
            r.is_quick_play.map(|b| b as i64),
            r.num_players.map(|n| n as i64),
            r.players.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.error_msg,
            r.boss_hp_left,
            r.ca_arms.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.twin_largos.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.eyes.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.voice_claw.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.aetherblade.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.old_lions_court.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.diagnostics.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.is_convergence.map(|b| b as i64),
            r.kaineng_phases.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.ura_health_regen,
            r.is_wvw.map(|b| b as i64),
            r.wvw_enemy_count.map(|n| n as i64),
            r.recorded_account,
            r.recorded_at,
            r.boss_duration,
            r.group_dps,
            r.is_story.map(|b| b as i64),
            r.map_id.map(|n| n as i64),
            serde_json::to_string(&r.notes).unwrap_or_else(|_| "[]".to_string()),
            r.wingman_status,
            r.wingman_account,
            r.discord_pending.map(|b| b as i64),
            r.ei_done.map(|b| b as i64),
            r.upload_done.map(|b| b as i64),
            r.vl_rank.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.boss_icon,
            r.instance_name,
            r.bosses_hp.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.bosses_phases.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.local_fallback as i64,
            r.dragonvoid_add_evidence.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()),
            r.cerus_empowered_stacks.map(|n| n as i64),
            crate::history_filter::boss_key_for(r.boss_name.as_deref()),
            crate::history_filter::encounter_type_for(r),
            r.is_favorite.map(|b| b as i64),
            r.cm_source,
            r.lcm_source,
            r.qp_source,
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod history_migration_tests {
    use super::*;
    use crate::history_filter::{row_to_upload_record, HISTORY_COLUMNS};

    fn record(path: &str, status: &str) -> crate::uploader::UploadRecord {
        let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
        crate::uploader::UploadRecord {
            file_path: path.to_string(),
            file_name,
            status: status.to_string(),
            ..Default::default()
        }
    }

    fn loaded(conn: &Connection) -> Vec<crate::uploader::UploadRecord> {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {HISTORY_COLUMNS} FROM history ORDER BY timestamp DESC, file_path DESC"
            ))
            .unwrap();
        stmt.query_map([], row_to_upload_record)
            .unwrap()
            .filter_map(|row| row.ok())
            .collect()
    }

    #[test]
    fn history_json_import_fills_empty_database_and_sets_marker() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();

        let inserted = migrate_history_json_records(
            &mut conn,
            &[
                record("D:/Logs/A.zevtc", "Completed"),
                record("D:/Logs/B.zevtc", "Failed"),
            ],
        )
        .unwrap();

        assert_eq!(inserted, 2);
        assert!(history_json_imported_conn(&conn).unwrap());
        assert_eq!(loaded(&conn).len(), 2);
    }

    #[test]
    fn history_json_import_is_idempotent_and_preserves_newer_rows() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();

        let newer = record("D:/Logs/A.zevtc", "Newer");
        insert_record_pub(&conn, &newer).unwrap();

        let old = record("D:/Logs/A.zevtc", "Old");
        let added = record("D:/Logs/C.zevtc", "Completed");

        let inserted = migrate_history_json_records(&mut conn, &[old.clone(), added.clone()]).unwrap();
        assert_eq!(inserted, 1, "only the missing row should be inserted");

        let rows = loaded(&conn);
        let a = rows
            .iter()
            .find(|row| row.file_path == "D:/Logs/A.zevtc")
            .unwrap();
        assert_eq!(a.status, "Newer", "an existing row must not be replaced");
        assert!(rows
            .iter()
            .any(|row| row.file_path == "D:/Logs/C.zevtc"));

        let second = migrate_history_json_records(&mut conn, &[old.clone(), added.clone()]).unwrap();
        assert_eq!(second, 0, "a retry should not insert duplicates");
        assert_eq!(loaded(&conn).len(), 2);
        let rows = loaded(&conn);
        let a = rows
            .iter()
            .find(|row| row.file_path == "D:/Logs/A.zevtc")
            .unwrap();
        assert_eq!(a.status, "Newer");
    }

    #[test]
    fn legacy_json_is_not_merged_into_non_empty_history_db() {
        assert!(legacy_json_can_be_imported(0));
        assert!(!legacy_json_can_be_imported(1));
    }
}
