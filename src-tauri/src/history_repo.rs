// Targeted History row operations.
//
// The full-table rewrite is still used by clear-all, migration, and a few
// recovery paths. These primitives let ordinary edits touch one row (or a
// small batch) without rewriting the rest of the history. Callers decide
// whether to wrap a batch in a transaction; every function here is a single
// statement unless noted.

use rusqlite::{Connection, OptionalExtension};

use crate::uploader::UploadRecord;

/// Delete the given history rows. Returns the number of rows deleted.
///
/// Paths are matched exactly as stored; callers pass paths from History or a
/// loaded record rather than a freshly typed/lower-cased path.
pub fn delete_history_paths(
    conn: &Connection,
    paths: &[String],
) -> Result<usize, rusqlite::Error> {
    if paths.is_empty() {
        return Ok(0);
    }

    let mut total = 0usize;
    for chunk in paths.chunks(500) {
        let placeholders = vec!["?"; chunk.len()].join(", ");
        let sql = format!("DELETE FROM history WHERE file_path IN ({placeholders})");
        let params = rusqlite::params_from_iter(chunk.iter().map(|path| path.as_str()));
        total += conn.execute(&sql, params)?;
    }
    Ok(total)
}

/// Set the favorite flag for one row. `None` clears it.
///
/// Returns false when no row had that path.
pub fn set_history_favorite(
    conn: &Connection,
    file_path: &str,
    value: Option<bool>,
) -> Result<bool, rusqlite::Error> {
    let current: Option<Option<i64>> = conn
        .query_row(
            "SELECT is_favorite FROM history WHERE file_path = ?1",
            [file_path],
            |row| row.get::<_, Option<i64>>(0),
        )
        .optional()?;
    let Some(current) = current else {
        return Ok(false);
    };
    let desired = value.map(|v| v as i64);
    if current == desired {
        return Ok(false);
    }
    let changed = conn.execute(
        "UPDATE history SET is_favorite = ?1 WHERE file_path = ?2",
        rusqlite::params![desired, file_path],
    )?;
    Ok(changed > 0)
}

/// Set the upload status for one row.
///
/// Returns false when no row had that path.
pub fn set_history_status(
    conn: &Connection,
    file_path: &str,
    status: &str,
) -> Result<bool, rusqlite::Error> {
    let current: Option<Option<String>> = conn
        .query_row(
            "SELECT status FROM history WHERE file_path = ?1",
            [file_path],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?;
    let Some(current) = current else {
        return Ok(false);
    };
    if current.as_deref() == Some(status) {
        return Ok(false);
    }
    let changed = conn.execute(
        "UPDATE history SET status = ?1 WHERE file_path = ?2",
        rusqlite::params![status, file_path],
    )?;
    Ok(changed > 0)
}

/// Set the VL rank JSON for one row. `None` clears the rank column.
///
/// Returns false when no row had that path.
pub fn set_history_vl_rank(
    conn: &Connection,
    file_path: &str,
    rank: Option<Vec<String>>,
) -> Result<bool, rusqlite::Error> {
    let serialized =
        rank.map(|ranks| serde_json::to_string(&ranks).unwrap_or_else(|_| "[]".to_string()));
    let current: Option<Option<String>> = conn
        .query_row(
            "SELECT vl_rank FROM history WHERE file_path = ?1",
            [file_path],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?;
    let Some(current) = current else {
        return Ok(false);
    };
    if current.as_deref() == serialized.as_deref() {
        return Ok(false);
    }
    let changed = conn.execute(
        "UPDATE history SET vl_rank = ?1 WHERE file_path = ?2",
        rusqlite::params![serialized, file_path],
    )?;
    Ok(changed > 0)
}

/// Set the Wingman status for one row and return the updated row.
///
/// `None` means no row had that path. If the status is already the requested
/// value, the row is returned unchanged without a write.
pub fn set_history_wingman_status(
    conn: &Connection,
    file_path: &str,
    status: &str,
) -> Result<Option<UploadRecord>, rusqlite::Error> {
    let Some(rec) = get_history_record(conn, file_path)? else {
        return Ok(None);
    };
    if rec.wingman_status.as_deref() == Some(status) {
        return Ok(Some(rec));
    }
    let changed = conn.execute(
        "UPDATE history SET wingman_status = ?1 WHERE file_path = ?2",
        rusqlite::params![status, file_path],
    )?;
    if changed == 0 {
        return Ok(None);
    }
    get_history_record(conn, file_path)
}

/// Read one history row by path, or `None` when it is not present.
pub fn get_history_record(
    conn: &Connection,
    file_path: &str,
) -> Result<Option<UploadRecord>, rusqlite::Error> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM history WHERE file_path = ?1",
        crate::history_filter::HISTORY_COLUMNS
    ))?;
    stmt.query_row([file_path], crate::history_filter::row_to_upload_record)
        .optional()
}

/// Read every history row for a path. Normally zero or one; kept as a batch so
/// callers can patch duplicates without assuming a single row.
pub fn get_history_records(
    conn: &Connection,
    file_path: &str,
) -> Result<Vec<UploadRecord>, rusqlite::Error> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM history WHERE file_path = ?1",
        crate::history_filter::HISTORY_COLUMNS
    ))?;
    let rows = stmt
        .query_map([file_path], crate::history_filter::row_to_upload_record)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Toggle the favorite flag for one row and return the new value.
///
/// `None` means the row does not exist; a row whose flag is NULL toggles to true.
pub fn toggle_history_favorite(
    conn: &Connection,
    file_path: &str,
) -> Result<Option<bool>, rusqlite::Error> {
    let current: Option<Option<i64>> = conn
        .query_row(
            "SELECT is_favorite FROM history WHERE file_path = ?1",
            [file_path],
            |row| row.get::<_, Option<i64>>(0),
        )
        .optional()?;
    let Some(current) = current else {
        return Ok(None);
    };
    let new_value = current.unwrap_or(0) == 0;
    set_history_favorite(conn, file_path, Some(new_value))?;
    Ok(Some(new_value))
}

/// Replace the notes array for one row, leaving every other column untouched.
pub fn set_history_notes(
    conn: &Connection,
    file_path: &str,
    notes: &[crate::uploader::LogNote],
) -> Result<bool, rusqlite::Error> {
    let exists: Option<String> = conn
        .query_row("SELECT file_path FROM history WHERE file_path = ?1", [file_path], |row| {
            row.get(0)
        })
        .optional()?;
    if exists.is_none() {
        return Ok(false);
    }
    let serialized = serde_json::to_string(notes).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let changed = conn.execute(
        "UPDATE history SET notes = ?1 WHERE file_path = ?2",
        rusqlite::params![serialized, file_path],
    )?;
    Ok(changed > 0)
}

/// Insert or replace one history row, keyed by `file_path`.
///
/// `INSERT OR REPLACE` preserves the existing replace semantics used by the
/// full history writer: an existing path is replaced rather than duplicated.
pub fn upsert_history_record(
    conn: &Connection,
    record: &UploadRecord,
) -> Result<(), rusqlite::Error> {
    crate::db::insert_record_pub(conn, record)
}

/// Replace existing history rows in one transaction; missing paths are skipped.
///
/// This is the batch equivalent of the old “replace matched rows” merge. It
/// does not insert paths that are absent from History, preserving that
/// contract. Returns the number of rows replaced. The caller passes a mutable
/// connection so this helper can commit its own transaction.
pub fn replace_history_rows_tx(
    conn: &mut Connection,
    updates: &std::collections::HashMap<String, UploadRecord>,
) -> Result<usize, rusqlite::Error> {
    let tx = conn.transaction()?;
    let mut replaced = 0usize;
    for (path, record) in updates {
        let exists: Option<String> = tx
            .query_row("SELECT file_path FROM history WHERE file_path = ?1", [path], |row| {
                row.get(0)
            })
            .optional()?;
        if exists.is_some() {
            crate::db::insert_record_pub(&tx, record)?;
            replaced += 1;
        }
    }
    tx.commit()?;
    Ok(replaced)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        conn
    }

    fn record(path: &str, status: &str, favorite: Option<bool>) -> UploadRecord {
        let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
        UploadRecord {
            file_path: path.to_string(),
            file_name,
            status: status.to_string(),
            is_favorite: favorite,
            ..Default::default()
        }
    }

    fn get(conn: &Connection, path: &str) -> UploadRecord {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {} FROM history WHERE file_path = ?1",
                crate::history_filter::HISTORY_COLUMNS
            ))
            .unwrap();
        stmt.query_row([path], crate::history_filter::row_to_upload_record)
            .unwrap()
    }

    fn count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM history", [], |row| row.get(0))
            .unwrap()
    }

    fn note_ids(notes: &[crate::uploader::LogNote]) -> Vec<String> {
        notes.iter().map(|n| n.id.clone()).collect()
    }

    #[test]
    fn delete_history_paths_touches_only_targeted_rows() {
        let conn = setup_db();
        let a = record("C:/Logs/A.zevtc", "Completed", None);
        let b = record("C:/Logs/B.zevtc", "Failed", Some(true));
        crate::db::insert_record_pub(&conn, &a).unwrap();
        crate::db::insert_record_pub(&conn, &b).unwrap();

        assert_eq!(
            delete_history_paths(&conn, &[a.file_path.clone()]).unwrap(),
            1
        );
        assert_eq!(count(&conn), 1);
        assert_eq!(get(&conn, &b.file_path).status, "Failed");
        assert_eq!(get(&conn, &b.file_path).is_favorite, Some(true));

        assert_eq!(delete_history_paths(&conn, &[]).unwrap(), 0);
        assert_eq!(
            delete_history_paths(&conn, &["C:/Logs/Missing.zevtc".to_string()]).unwrap(),
            0
        );
    }

    #[test]
    fn targeted_column_updates_change_only_the_target_row() {
        let conn = setup_db();
        let a = record("C:/Logs/A.zevtc", "Completed", None);
        let b = record("C:/Logs/B.zevtc", "Failed", None);
        crate::db::insert_record_pub(&conn, &a).unwrap();
        crate::db::insert_record_pub(&conn, &b).unwrap();

        assert!(set_history_favorite(&conn, &a.file_path, Some(true)).unwrap());
        assert_eq!(get(&conn, &a.file_path).is_favorite, Some(true));
        assert!(set_history_favorite(&conn, &a.file_path, None).unwrap());
        assert_eq!(get(&conn, &a.file_path).is_favorite, None);
        assert!(!set_history_favorite(&conn, &a.file_path, None).unwrap());

        assert!(set_history_status(&conn, &a.file_path, "Uploaded").unwrap());
        assert_eq!(get(&conn, &a.file_path).status, "Uploaded");
        assert!(!set_history_status(&conn, &a.file_path, "Uploaded").unwrap());

        assert!(set_history_vl_rank(
            &conn,
            &a.file_path,
            Some(vec!["VL Rank 1".to_string()])
        )
        .unwrap());
        assert_eq!(
            get(&conn, &a.file_path).vl_rank,
            Some(vec!["VL Rank 1".to_string()])
        );
        assert!(set_history_vl_rank(&conn, &a.file_path, None).unwrap());
        assert_eq!(get(&conn, &a.file_path).vl_rank, None);

        // The other row's data is untouched.
        assert_eq!(get(&conn, &b.file_path).status, "Failed");
        assert_eq!(get(&conn, &b.file_path).is_favorite, None);
        assert_eq!(get(&conn, &b.file_path).vl_rank, None);
    }

    #[test]
    fn set_history_wingman_status_updates_only_the_target_row() {
        let conn = setup_db();
        let a = record("C:/Logs/A.zevtc", "Completed", None);
        let mut b = record("C:/Logs/B.zevtc", "Failed", None);
        b.wingman_status = Some("imported".to_string());
        crate::db::insert_record_pub(&conn, &a).unwrap();
        crate::db::insert_record_pub(&conn, &b).unwrap();

        let updated = set_history_wingman_status(&conn, &a.file_path, "in_progress")
            .unwrap()
            .expect("row should exist");
        assert_eq!(updated.wingman_status.as_deref(), Some("in_progress"));
        assert_eq!(get(&conn, &a.file_path).status, "Completed");

        // The other row's Wingman status is untouched.
        assert_eq!(
            get(&conn, &b.file_path).wingman_status.as_deref(),
            Some("imported")
        );

        // Setting the same value is a clean no-op that still returns the row.
        let same = set_history_wingman_status(&conn, &a.file_path, "in_progress")
            .unwrap()
            .expect("row should exist");
        assert_eq!(same.wingman_status.as_deref(), Some("in_progress"));

        assert!(
            set_history_wingman_status(&conn, "C:/Logs/Missing.zevtc", "done")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn upsert_history_record_replaces_an_existing_row() {
        let conn = setup_db();
        let a = record("C:/Logs/A.zevtc", "Completed", None);
        let b = record("C:/Logs/B.zevtc", "Failed", None);
        crate::db::insert_record_pub(&conn, &a).unwrap();
        crate::db::insert_record_pub(&conn, &b).unwrap();

        upsert_history_record(&conn, &record("C:/Logs/A.zevtc", "Uploaded", None)).unwrap();

        assert_eq!(count(&conn), 2);
        assert_eq!(get(&conn, &a.file_path).status, "Uploaded");
        assert_eq!(get(&conn, &b.file_path).status, "Failed");
    }

    #[test]
    fn replace_history_rows_tx_replaces_existing_and_skips_missing() {
        let mut conn = setup_db();
        let a = record("C:/Logs/A.zevtc", "Completed", None);
        let b = record("C:/Logs/B.zevtc", "Failed", None);
        crate::db::insert_record_pub(&conn, &a).unwrap();
        crate::db::insert_record_pub(&conn, &b).unwrap();

        let mut updates = std::collections::HashMap::new();
        updates.insert(
            a.file_path.clone(),
            record("C:/Logs/A.zevtc", "Uploaded", None),
        );
        updates.insert(
            "C:/Logs/Missing.zevtc".to_string(),
            record("C:/Logs/Missing.zevtc", "Completed", None),
        );

        assert_eq!(replace_history_rows_tx(&mut conn, &updates).unwrap(), 1);
        assert_eq!(count(&conn), 2);
        assert_eq!(get(&conn, &a.file_path).status, "Uploaded");
        assert_eq!(get(&conn, &b.file_path).status, "Failed");
    }

    #[test]
    fn replace_history_rows_tx_leaves_unrelated_rows_untouched() {
        let mut conn = setup_db();
        let a = record("C:/Logs/A.zevtc", "Completed", None);
        let mut b = record("C:/Logs/B.zevtc", "Failed", Some(true));
        b.vl_rank = Some(vec!["VL Rank 9".to_string()]);
        b.notes = vec![crate::uploader::LogNote {
            id: "keep".to_string(),
            text: "keep me".to_string(),
            created_at: "2026-12-01T00:00:00Z".to_string(),
        }];
        let c = record("C:/Logs/C.zevtc", "Wipe", None);
        crate::db::insert_record_pub(&conn, &a).unwrap();
        crate::db::insert_record_pub(&conn, &b).unwrap();
        crate::db::insert_record_pub(&conn, &c).unwrap();

        let mut updates = std::collections::HashMap::new();
        updates.insert(
            a.file_path.clone(),
            record("C:/Logs/A.zevtc", "Uploaded", None),
        );

        assert_eq!(replace_history_rows_tx(&mut conn, &updates).unwrap(), 1);
        assert_eq!(count(&conn), 3);

        let b_after = get(&conn, &b.file_path);
        assert_eq!(b_after.status, "Failed");
        assert_eq!(b_after.is_favorite, Some(true));
        assert_eq!(b_after.vl_rank, Some(vec!["VL Rank 9".to_string()]));
        assert_eq!(note_ids(&b_after.notes), vec!["keep".to_string()]);
        assert_eq!(get(&conn, &c.file_path).status, "Wipe");
    }

    #[test]
    fn toggle_history_favorite_flips_null_to_true_then_false() {
        let conn = setup_db();
        let a = record("C:/Logs/A.zevtc", "Completed", None);
        crate::db::insert_record_pub(&conn, &a).unwrap();

        assert_eq!(toggle_history_favorite(&conn, &a.file_path).unwrap(), Some(true));
        assert_eq!(get(&conn, &a.file_path).is_favorite, Some(true));
        assert_eq!(toggle_history_favorite(&conn, &a.file_path).unwrap(), Some(false));
        assert_eq!(get(&conn, &a.file_path).is_favorite, Some(false));
        assert_eq!(toggle_history_favorite(&conn, &a.file_path).unwrap(), Some(true));
        assert_eq!(toggle_history_favorite(&conn, "C:/Logs/Missing.zevtc").unwrap(), None);
    }

    #[test]
    fn set_history_notes_replaces_only_the_notes_column() {
        let conn = setup_db();
        let a = record("C:/Logs/A.zevtc", "Completed", Some(true));
        crate::db::insert_record_pub(&conn, &a).unwrap();

        let first = crate::uploader::LogNote {
            id: "n1".to_string(),
            text: "first".to_string(),
            created_at: "2026-12-16T00:00:00Z".to_string(),
        };
        let second = crate::uploader::LogNote {
            id: "n2".to_string(),
            text: "second".to_string(),
            created_at: "2026-12-16T00:01:00Z".to_string(),
        };

        assert!(set_history_notes(&conn, &a.file_path, &[first.clone()]).unwrap());
        assert_eq!(note_ids(&get(&conn, &a.file_path).notes), vec!["n1".to_string()]);

        assert!(set_history_notes(&conn, &a.file_path, &[second.clone(), first.clone()]).unwrap());
        assert_eq!(
            note_ids(&get(&conn, &a.file_path).notes),
            vec!["n2".to_string(), "n1".to_string()]
        );
        // Other columns are untouched by a notes-only write.
        let rec = get(&conn, &a.file_path);
        assert_eq!(rec.status, "Completed");
        assert_eq!(rec.is_favorite, Some(true));

        assert!(!set_history_notes(&conn, "C:/Logs/Missing.zevtc", &[]).unwrap());
    }
}