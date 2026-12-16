// Delete failed logs from History and from disk.
//
// The frontend only offers this for logs that EI/dps.report could not parse or
// reject; this module deliberately does not try to guess which failures are
// retryable. It removes the History record, then deletes the source EVTC file.
// If a file cannot be deleted, the record is restored to History so the app
// never claims a file is gone while it is still on disk.

use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

use tauri::AppHandle;

use crate::config;
use crate::uploader::UploadRecord;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedFileResult {
    pub file_path: String,
    pub existed: bool,
    pub deleted: bool,
    pub bytes: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteHistoryFilesResult {
    pub requested: usize,
    pub history_removed: usize,
    pub files: Vec<DeletedFileResult>,
    pub bytes_freed: u64,
    pub errors: Vec<String>,
}

fn is_log_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()),
        Some(ext) if ext == "evtc" || ext == "zevtc"
    )
}

fn restore_record(app: &AppHandle, record: &UploadRecord) -> Result<(), String> {
    let target = config::normalize_path(&record.file_path);
    config::with_history_mut(app, |history| {
        if history
            .iter()
            .any(|r| config::normalize_path(&r.file_path) == target)
        {
            false
        } else {
            history.push(record.clone());
            true
        }
    })?;
    config::invalidate_history_set(app);
    Ok(())
}

/// Remove the given History records and their source log files.
///
/// History and files are the only stores changed. Feed snapshots and Folder
/// entries are deliberately left untouched so they remain independent of the
/// History row; callers can delete those separately.
///
/// History is updated first. If that write fails, no file is touched. If a
/// individual file cannot be deleted, that record is restored to History and
/// reported in `errors`; successfully deleted records stay removed.
#[tauri::command]
pub async fn delete_history_logs_and_files(
    app: AppHandle,
    file_paths: Vec<String>,
) -> Result<DeleteHistoryFilesResult, String> {
    let mut wanted: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for path in file_paths {
        let normalized = config::normalize_path(&path);
        if seen.insert(normalized.clone()) {
            wanted.push(normalized);
        }
    }

    if wanted.is_empty() {
        return Ok(DeleteHistoryFilesResult {
            requested: 0,
            history_removed: 0,
            files: Vec::new(),
            bytes_freed: 0,
            errors: Vec::new(),
        });
    }

    let history = config::load_history(&app);
    let mut targets: Vec<UploadRecord> = Vec::new();
    for path in &wanted {
        if let Some(record) = history
            .iter()
            .find(|r| config::normalize_path(&r.file_path) == *path)
        {
            targets.push(record.clone());
        }
    }

    if targets.is_empty() {
        return Ok(DeleteHistoryFilesResult {
            requested: wanted.len(),
            history_removed: 0,
            files: Vec::new(),
            bytes_freed: 0,
            errors: vec!["No matching History records found.".to_string()],
        });
    }

    let target_paths: HashSet<String> = targets
        .iter()
        .map(|r| config::normalize_path(&r.file_path))
        .collect();

    // Remove the History records first. If this fails, leave every file alone.
        // A targeted delete avoids rewriting unrelated rows; the pre-SQL fallback
        // keeps the old full-history rewrite for installs without a shelf DB.
        match config::with_history_db(&app, |conn| {
            let paths: Vec<String> = targets.iter().map(|r| r.file_path.clone()).collect();
            Ok(crate::history_repo::delete_history_paths(conn, &paths)? > 0)
        })
        .map_err(|e| format!("Could not update History, so no files were deleted: {e}"))? {
            Some(_) => {}
            None => {
                config::with_history_mut(&app, |history| {
                    let before = history.len();
                    history.retain(|r| !target_paths.contains(&config::normalize_path(&r.file_path)));
                    history.len() != before
                })?;
            }
        }
        config::invalidate_history_set(&app);

    let mut files = Vec::with_capacity(targets.len());
    let mut errors = Vec::new();
    let mut bytes_freed = 0u64;
    let mut history_removed = 0usize;

    for record in &targets {
        let mut result = DeletedFileResult {
            file_path: record.file_path.clone(),
            existed: false,
            deleted: false,
            bytes: 0,
            error: None,
        };
        let mut keep_record = false;

        match fs::symlink_metadata(&record.file_path) {
            Ok(meta) => {
                result.existed = true;
                if !meta.file_type().is_file() {
                    result.error = Some("Not a regular file (directory or symlink); left in History.".to_string());
                    keep_record = true;
                } else if !is_log_file(Path::new(&record.file_path)) {
                    result.error = Some("Not a .evtc/.zevtc log file; left in History.".to_string());
                    keep_record = true;
                } else {
                    match fs::remove_file(&record.file_path) {
                        Ok(()) => {
                            result.deleted = true;
                            result.bytes = meta.len();
                            bytes_freed += meta.len();
                        }
                        Err(e) => {
                            result.error = Some(format!("Could not delete file: {e}"));
                            keep_record = true;
                        }
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // The History entry is stale; removing it is the correct cleanup.
                result.deleted = true;
            }
            Err(e) => {
                result.error = Some(format!("Could not inspect file: {e}"));
                keep_record = true;
            }
        }

        if keep_record {
            if let Err(e) = restore_record(&app, record) {
                result.error = Some(format!(
                    "{}; could not restore the History entry: {e}",
                    result.error.unwrap_or_else(|| "unknown error".to_string())
                ));
            }
            errors.push(format!("{}: {}", record.file_name, result.error.as_deref().unwrap_or("unknown error")));
        } else {
            history_removed += 1;
            crate::ei_runner::remove_log_caches(&app, &record.file_path);
            if let Some(url) = record.url.as_deref() {
                if let Err(e) = crate::uploader::invalidate_log_cache(app.clone(), url.to_string()).await {
                    eprintln!("[delete-logs] cache purge warning for {}: {e}", record.file_name);
                }
            }
        }

        files.push(result);
    }

    Ok(DeleteHistoryFilesResult {
        requested: targets.len(),
        history_removed,
        files,
        bytes_freed,
        errors,
    })
}