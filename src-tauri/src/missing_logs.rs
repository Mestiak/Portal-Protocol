// Missing-log scanner: derives logs on disk that are absent from History.
// Pure scan logic is separated from Tauri wiring so the counting/pagination rules
// are testable without a running app.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::AppHandle;

const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MissingStatus {
    Ready,
    Queued,
    Active,
}

#[allow(non_snake_case)]
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MissingLogItem {
    pub path: String,
    pub name: String,
    pub relativePath: String,
    pub sizeBytes: u64,
    pub modifiedMs: u64,
    pub status: MissingStatus,
}

#[allow(non_snake_case)]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingLogsSnapshot {
    pub schemaVersion: u32,
    pub folderPath: String,
    pub folderName: String,
    pub totalLogs: u32,
    pub missingCount: u32,
    pub readyCount: u32,
    pub queuedCount: u32,
    pub activeCount: u32,
    pub unreadableCount: u32,
    pub excludedConvergences: u32,
    pub excludedMinFight: u32,
    pub scannedAtMs: u64,
    pub error: Option<String>,
    pub items: Vec<MissingLogItem>,
    pub hasMore: bool,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingScanOptions {
    pub exclude_convergences: bool,
    #[serde(default)]
    pub include_min_fight_skipped: bool,
}

/// Scan a log folder and return one page of logs that are not in History.
///
/// `queue_entries` is `(path, state)` from the live upload queue; only `queued` and
/// `active` entries make a log pending. Paths are compared with the same normalization
/// the uploader/history uses (forward slashes normalized to backslashes, trimmed,
/// lowercased).
#[allow(dead_code)]
pub fn scan_missing_logs_sync(
    root: &Path,
    history_paths: &HashSet<String>,
    queue_entries: &[(String, String)],
    now_ms: u64,
    stability_ms: u64,
    offset: usize,
    limit: usize,
) -> Result<MissingLogsSnapshot, String> {
    scan_missing_logs_filtered_sync(
        root,
        history_paths,
        queue_entries,
        now_ms,
        stability_ms,
        offset,
        limit,
        MissingScanOptions::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn scan_missing_logs_filtered_sync(
    root: &Path,
    history_paths: &HashSet<String>,
    queue_entries: &[(String, String)],
    now_ms: u64,
    stability_ms: u64,
    offset: usize,
    limit: usize,
    options: MissingScanOptions,
) -> Result<MissingLogsSnapshot, String> {
    if limit == 0 {
        return Err("Page limit must be greater than zero".to_string());
    }
    let root_metadata = fs::metadata(root)
        .map_err(|e| format!("Cannot read log folder '{}': {e}", root.display()))?;
    if !root_metadata.is_dir() {
        return Err(format!("Log folder is not a directory: {}", root.display()));
    }

    let mut log_files = Vec::new();
    let mut unreadable_count = 0u32;
    collect_log_files(
        root,
        root,
        now_ms,
        stability_ms,
        &mut log_files,
        &mut unreadable_count,
    )?;

    let history: HashSet<String> = history_paths
        .iter()
        .map(|path| crate::config::normalize_path(path))
        .collect();
    let mut queue: HashMap<String, String> = queue_entries
        .iter()
        .map(|(path, state)| (crate::config::normalize_path(path), state.clone()))
        .collect();

    let mut missing: Vec<MissingLogItem> = Vec::new();
    let total_logs = log_files.len() as u32;

    for mut item in log_files {
        let normalized = crate::config::normalize_path(&item.path);
        if history.contains(&normalized) {
            continue;
        }
        let status = match queue.remove(&normalized).as_deref() {
                    Some("active") | Some("processing") => MissingStatus::Active,
                    Some("queued") => MissingStatus::Queued,
                    _ => MissingStatus::Ready,
                };
        item.status = status;
        missing.push(item);
    }

    // Min-fight is intentionally not filtered here: each upload checks its own
    // duration before uploading (see uploader.rs). Filtering in the scan would
    // require reading every log before Start and defeat the in-flight behavior.
    let excluded_convergences = if options.exclude_convergences {
        missing
            .iter()
            .filter(|item| item.status == MissingStatus::Ready && is_convergence_like(item))
            .count() as u32
    } else {
        0
    };
    let excluded_min_fight = 0u32;
    if options.exclude_convergences {
        missing.retain(|item| {
            if item.status != MissingStatus::Ready {
                return true;
            }
            !is_convergence_like(item)
        });
    }

    let ready_count = missing
        .iter()
        .filter(|item| item.status == MissingStatus::Ready)
        .count() as u32;
    let queued_count = missing
        .iter()
        .filter(|item| item.status == MissingStatus::Queued)
        .count() as u32;
    let active_count = missing
        .iter()
        .filter(|item| item.status == MissingStatus::Active)
        .count() as u32;

    missing.sort_by(|a, b| {
        b.modifiedMs
            .cmp(&a.modifiedMs)
            .then_with(|| a.path.cmp(&b.path))
    });

    let missing_count = missing.len() as u32;
    let page: Vec<MissingLogItem> = missing.into_iter().skip(offset).take(limit).collect();
    let has_more = offset.saturating_add(page.len()) < missing_count as usize;

    Ok(MissingLogsSnapshot {
        schemaVersion: SCHEMA_VERSION,
        folderPath: root.to_string_lossy().into_owned(),
        folderName: root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("logs")
            .to_string(),
        totalLogs: total_logs,
        missingCount: missing_count,
        readyCount: ready_count,
        queuedCount: queued_count,
        activeCount: active_count,
        unreadableCount: unreadable_count,
        excludedConvergences: excluded_convergences,
        excludedMinFight: excluded_min_fight,
        scannedAtMs: now_ms,
        error: None,
        items: page,
        hasMore: has_more,
    })
}

fn collect_log_files(
    dir: &Path,
    root: &Path,
    now_ms: u64,
    stability_ms: u64,
    out: &mut Vec<MissingLogItem>,
    unreadable_count: &mut u32,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| {
        if dir == root {
            format!("Cannot read log folder '{}': {e}", root.display())
        } else {
            format!("Cannot read subfolder '{}': {e}", dir.display())
        }
    })?;

    for entry_result in entries {
        let entry = match entry_result {
            Ok(entry) => entry,
            Err(_) => {
                *unreadable_count += 1;
                continue;
            }
        };
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => {
                *unreadable_count += 1;
                continue;
            }
        };
        if file_type.is_symlink() {
            // Avoid symlink loops and path roots that do not match History.
            continue;
        }
        if file_type.is_dir() {
            collect_log_files(
                &entry.path(),
                root,
                now_ms,
                stability_ms,
                out,
                unreadable_count,
            )?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }

        let lower_name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !lower_name.ends_with(".evtc") && !lower_name.ends_with(".zevtc") {
            continue;
        }

        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => {
                *unreadable_count += 1;
                continue;
            }
        };
        if metadata.len() == 0 {
            continue;
        }
        let modified = match metadata.modified() {
            Ok(modified) => modified,
            Err(_) => {
                *unreadable_count += 1;
                continue;
            }
        };
        let modified_ms = match modified.duration_since(std::time::UNIX_EPOCH) {
            Ok(duration) => duration.as_millis() as u64,
            Err(_) => {
                *unreadable_count += 1;
                continue;
            }
        };
        // Future timestamps and recently modified files are not stable yet.
        if now_ms < modified_ms || now_ms.saturating_sub(modified_ms) < stability_ms {
            continue;
        }

        let path = entry.path();
        let relative_path = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        out.push(MissingLogItem {
            path: path.to_string_lossy().into_owned(),
            name: entry.file_name().to_string_lossy().into_owned(),
            relativePath: relative_path,
            sizeBytes: metadata.len(),
            modifiedMs: modified_ms,
            status: MissingStatus::Ready,
        });
    }
    Ok(())
}

#[allow(non_snake_case)]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingStartResult {
    pub requested: u32,
    pub enqueued: u32,
    pub alreadyQueued: u32,
    pub paused: bool,
    pub error: Option<String>,
    pub items: Vec<MissingBatchItem>,
    pub excludedConvergences: u32,
    pub excludedMinFight: u32,
}

#[allow(dead_code)] // Serialized as the batch wire contract; variants are set by the frontend/backend transitions.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MissingBatchStatus {
    Queued,
    Uploading,
    Completed,
    Failed,
    OnHold,
    Excluded,
    Deleted,
}

#[allow(non_snake_case)]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingBatchItem {
    pub path: String,
    pub name: String,
    pub relativePath: String,
    pub sizeBytes: u64,
    pub modifiedMs: u64,
    pub status: MissingBatchStatus,
    pub error: Option<String>,
    pub check_min_fight: bool,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MissingStartOptions {
    pub exclude_convergences: bool,
    pub check_min_fight: bool,
    pub delete_min_fight: bool,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// True when `path` exists and lives under `root`.
///
/// Markers and the configured folder can differ in letter case (skip records
/// are sometimes written lowercase while the setting keeps the user's casing),
/// and `Path::starts_with` is case-sensitive, so canonicalize when possible and
/// fall back to a case-insensitive prefix comparison.
fn path_is_within_root(path: &str, root: &Path) -> bool {
    let candidate = Path::new(path);
    if !candidate.exists() {
        return false;
    }
    if let (Ok(candidate_canonical), Ok(root_canonical)) =
        (fs::canonicalize(candidate), fs::canonicalize(root))
    {
        if candidate_canonical.starts_with(&root_canonical) {
            return true;
        }
    }
    let candidate_lower = candidate.to_string_lossy().to_lowercase();
    let root_lower = root
        .to_string_lossy()
        .trim_end_matches('\\')
        .to_lowercase();
    candidate_lower == root_lower || candidate_lower.starts_with(&format!("{}\\", root_lower))
}

#[cfg(test)]
mod path_scope_tests {
    use super::path_is_within_root;
    use std::path::Path;

    #[test]
        fn path_is_within_root_ignores_case() {
            let root = std::env::temp_dir().join(format!("pp_path_case_{}", std::process::id()));
            let canonical_root = root.join("Arclogs");
            let lower_root = root.join("arclogs");
            let file = canonical_root.join("sub").join("log.zevtc");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, b"").unwrap();

            assert!(path_is_within_root(file.to_str().unwrap(), &lower_root));

            let outside = root.join("Other");
                        let outside_file = outside.join("log.zevtc");
                        std::fs::create_dir_all(&outside).unwrap();
                        std::fs::write(&outside_file, b"").unwrap();
            assert!(!path_is_within_root(outside_file.to_str().unwrap(), &lower_root));

            std::fs::remove_dir_all(&root).ok();
        }

    #[test]
    fn path_is_within_root_ignores_missing_files() {
        let root = Path::new("C:\\definitely-not-a-real-folder");
        assert!(!path_is_within_root("C:\\definitely-not-a-real-folder\\log.zevtc", root));
    }
}

fn scan_snapshot_for_app(
    app: &AppHandle,
    offset: usize,
    limit: usize,
    options: MissingScanOptions,
) -> Result<MissingLogsSnapshot, String> {
    let config = crate::config::load_config(app);
    if config.logs_directory.trim().is_empty() {
        return Err("No log folder is configured. Choose a log folder in Settings first.".to_string());
    }
    let root = std::path::PathBuf::from(&config.logs_directory);
    let history_paths: Vec<String> = {
        let guard = crate::config::history_file_set()
            .ok_or("History is not loaded yet. Restart the app and try again.")?;
        guard.iter().cloned().collect()
    };
    let history: HashSet<String> = history_paths.into_iter().collect();
    let mut history = history;
    let skipped_min_fight = if options.include_min_fight_skipped {
        Vec::new()
    } else {
        load_min_fight_skipped(app)
    };
    if !options.include_min_fight_skipped {
        for skipped in &skipped_min_fight {
            history.insert(crate::config::normalize_path(skipped));
        }
    }
    let queue_entries = crate::uploader::queue_entries();
    let stability_ms = config
        .watch_stability_delay_ms
        .saturating_add(1500)
        .max(2000);
    let mut snapshot = scan_missing_logs_filtered_sync(
        &root,
        &history,
        &queue_entries,
        now_ms(),
        stability_ms,
        offset,
        limit,
        options,
    )?;
    // The scan already hid these paths via history. Count only existing regular
        // files so a stale marker from a deleted log doesn't inflate the "excluded"
        // total in the modal summary.
        snapshot.excludedMinFight = skipped_min_fight
                .iter()
                .filter(|path| {
                    path_is_within_root(path, &root)
                        && fs::symlink_metadata(path)
                            .map(|meta| meta.file_type().is_file())
                            .unwrap_or(false)
                })
                .count() as u32;
    Ok(snapshot)
}

#[tauri::command]
pub async fn scan_missing_logs(
    app: AppHandle,
    options: MissingScanOptions,
) -> Result<MissingLogsSnapshot, String> {
    let app_handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        scan_snapshot_for_app(&app_handle, 0, 200, options)
    })
    .await
    .map_err(|e| format!("Missing-log scan failed: {e}"))?
}

#[tauri::command]
pub async fn get_missing_logs_page(
    app: AppHandle,
    offset: u32,
    limit: u32,
    options: MissingScanOptions,
) -> Result<Vec<MissingLogItem>, String> {
    if limit == 0 || limit > 500 {
        return Err("Page limit must be between 1 and 500".to_string());
    }
    let app_handle = app.clone();
    let offset = offset as usize;
    let limit = limit as usize;
    let snapshot = tauri::async_runtime::spawn_blocking(move || {
        scan_snapshot_for_app(&app_handle, offset, limit, options)
    })
    .await
    .map_err(|e| format!("Missing-log scan failed: {e}"))?
    .map_err(|e| e)?;
    Ok(snapshot.items)
}

fn is_convergence_like(item: &MissingLogItem) -> bool {
    let hay = format!("{}/{}", item.relativePath, item.name).to_lowercase();
    hay.contains("convergence") || hay.contains("convergences")
}

#[derive(Serialize, Deserialize, Default)]
struct MinFightSkippedStore {
    #[serde(default)]
    paths: Vec<String>,
}

fn min_fight_skipped_path(app: &AppHandle) -> std::path::PathBuf {
    let mut path = crate::config::get_config_dir(app);
    path.push("min_fight_skipped.json");
    path
}

fn load_min_fight_skipped(app: &AppHandle) -> Vec<String> {
    load_min_fight_skip_records(app)
        .into_iter()
        .map(|record| record.path)
        .collect()
}

fn json_min_fight_skip_records(app: &AppHandle) -> Vec<crate::db_normalization::MinFightSkipRecord> {
    let path = min_fight_skipped_path(app);
    fs::read_to_string(path)
        .ok()
        .and_then(|content| serde_json::from_str::<MinFightSkippedStore>(&content).ok())
        .map(|store| {
            store
                .paths
                .into_iter()
                .map(|path| crate::db_normalization::MinFightSkipRecord {
                    path,
                    duration_sec: None,
                    limit_sec: None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn load_min_fight_skip_records(app: &AppHandle) -> Vec<crate::db_normalization::MinFightSkipRecord> {
    match crate::db_normalization::load_min_fight_skip_records_db(app) {
        Ok(Some(records)) => return records,
        Ok(None) => {}
        Err(e) => eprintln!("Failed to read min-fight skips from SQLite, using JSON: {e}"),
    }
    json_min_fight_skip_records(app)
}

fn save_min_fight_skipped(
    app: &AppHandle,
    records: &[crate::db_normalization::MinFightSkipRecord],
) -> Result<(), String> {
    match crate::db_normalization::save_min_fight_skips_db(app, records) {
        Ok(Some(())) => {
            // Keep the legacy JSON mirror current so a future SQLite failure still
            // has the paths available. Metadata is the SQL source of truth.
            let paths: Vec<String> = records.iter().map(|r| r.path.clone()).collect();
            let store = MinFightSkippedStore { paths };
            let json = serde_json::to_string(&store).map_err(|e| e.to_string())?;
            if let Err(e) = fs::write(min_fight_skipped_path(app), json) {
                eprintln!("Failed to write min-fight skips JSON mirror: {e}");
            }
            return Ok(());
        }
        Ok(None) => {}
        Err(e) => return Err(e),
    }
    let paths: Vec<String> = records.iter().map(|r| r.path.clone()).collect();
    let store = MinFightSkippedStore { paths };
    let json = serde_json::to_string(&store).map_err(|e| e.to_string())?;
    fs::write(min_fight_skipped_path(app), json).map_err(|e| e.to_string())
}

/// Remember a log that was skipped for being under the min-fight threshold, so
/// it does not reappear in the missing-log list on the next scan/refresh.
pub fn mark_min_fight_skipped(
    app: &AppHandle,
    path: &str,
    duration_sec: Option<f64>,
    limit_sec: Option<f64>,
) -> Result<(), String> {
    let normalized = crate::config::normalize_path(path);
    let mut records = load_min_fight_skip_records(app);
    if let Some(record) = records
        .iter_mut()
        .find(|r| crate::config::normalize_path(&r.path) == normalized)
    {
        record.duration_sec = duration_sec;
        record.limit_sec = limit_sec;
    } else {
        records.push(crate::db_normalization::MinFightSkipRecord {
            path: normalized,
            duration_sec,
            limit_sec,
        });
    }
    save_min_fight_skipped(app, &records)
}

/// Forget a min-fight skip so a manual upload / manual retry can process it.
pub fn clear_min_fight_skipped(app: &AppHandle, path: &str) -> Result<(), String> {
    let normalized = crate::config::normalize_path(path);
    let records = load_min_fight_skip_records(app);
    let filtered: Vec<crate::db_normalization::MinFightSkipRecord> = records
        .into_iter()
        .filter(|r| crate::config::normalize_path(&r.path) != normalized)
        .collect();
    save_min_fight_skipped(app, &filtered)
}

fn is_log_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()),
        Some(ext) if ext == "evtc" || ext == "zevtc"
    )
}

/// Delete one short log, but only if it is a regular `.evtc`/`.zevtc` file
/// inside the configured log folder. Returns an error and leaves the file in
/// place when any safety check fails.
pub(crate) fn delete_short_log_file(path: &str, root: &str) -> Result<(), String> {
    let file = Path::new(path);
    let meta = fs::symlink_metadata(file)
        .map_err(|e| format!("Could not inspect '{}': {e}", file.display()))?;
    if !meta.file_type().is_file() {
        return Err("Not a regular file (directory or symlink); left in place.".into());
    }
    if !is_log_file(file) {
        return Err("Not a .evtc/.zevtc log file; left in place.".into());
    }

    let canonical_root = fs::canonicalize(root)
        .map_err(|e| format!("Could not resolve log folder '{}': {e}", root))?;
    let canonical_file = fs::canonicalize(file)
        .map_err(|e| format!("Could not resolve '{}': {e}", file.display()))?;
    if !canonical_file.starts_with(&canonical_root) {
        return Err("File is outside the configured log folder; left in place.".into());
    }

    fs::remove_file(file).map_err(|e| format!("Could not delete '{}': {e}", file.display()))
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MinFightDeleteItem {
    pub path: String,
    pub name: String,
    pub deleted: bool,
    pub kept: bool,
    pub duration_sec: Option<f64>,
    pub limit_sec: Option<f64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MinFightDeleteResult {
    pub requested: usize,
    pub deleted: u32,
    pub kept: u32,
    pub failed: u32,
    pub items: Vec<MinFightDeleteItem>,
}

fn delete_min_fight_logs_sync(app: &AppHandle) -> Result<MinFightDeleteResult, String> {
    let cfg = crate::config::load_config(app);
    if cfg.logs_directory.trim().is_empty() {
        return Err("No log folder is configured. Choose a log folder in Settings first.".into());
    }
    if cfg.min_log_seconds <= 0.0 {
        return Err("Min fight seconds is 0; there are no short logs to delete.".into());
    }

    let root = cfg.logs_directory.clone();
    let canonical_root = fs::canonicalize(&root)
        .map_err(|e| format!("Could not resolve log folder '{}': {e}", root))?;
    let history: HashSet<String> = crate::config::load_history(app)
        .into_iter()
        .map(|r| crate::config::normalize_path(&r.file_path))
        .collect();
    let feed: HashSet<String> = crate::config::load_feed(app)
        .into_iter()
        .map(|p| crate::config::normalize_path(&p))
        .collect();
    let mut sessions: HashSet<String> = HashSet::new();
    for session in &cfg.sessions {
        for log in &session.logs {
            sessions.insert(crate::config::normalize_path(&log.file_path));
        }
        if let Some(subfolders) = &session.subfolders {
            for subfolder in subfolders {
                for log in &subfolder.logs {
                    sessions.insert(crate::config::normalize_path(&log.file_path));
                }
            }
        }
    }

    let markers = load_min_fight_skipped(app);
    let requested = markers.len();
    let mut items = Vec::with_capacity(requested);
    for path in markers {
        let name = Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        let mut item = MinFightDeleteItem {
            path: path.clone(),
            name,
            deleted: false,
            kept: false,
            duration_sec: None,
            limit_sec: Some(cfg.min_log_seconds),
            error: None,
        };

        let normalized = crate::config::normalize_path(&path);
        if history.contains(&normalized) || feed.contains(&normalized) || sessions.contains(&normalized) {
            item.kept = true;
            item.error = Some(
                "Referenced by History, Feed, or a Folder/Session; not deleted.".to_string(),
            );
            items.push(item);
            continue;
        }

        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let _ = clear_min_fight_skipped(app, &path);
                item.kept = true;
                item.error = Some("File is already gone; marker cleared.".to_string());
                items.push(item);
                continue;
            }
            Err(e) => {
                item.kept = true;
                item.error = Some(format!("Could not inspect file: {e}"));
                items.push(item);
                continue;
            }
        };

        if !meta.file_type().is_file() || !is_log_file(Path::new(&path)) {
            item.kept = true;
            item.error = Some("Not a regular .evtc/.zevtc file; left in place.".to_string());
            items.push(item);
            continue;
        }

        let canonical_file = match fs::canonicalize(&path) {
            Ok(path) => path,
            Err(e) => {
                item.kept = true;
                item.error = Some(format!("Could not resolve file: {e}"));
                items.push(item);
                continue;
            }
        };
        if !canonical_file.starts_with(&canonical_root) {
            item.kept = true;
            item.error = Some("File is outside the configured log folder; left in place.".to_string());
            items.push(item);
            continue;
        }

        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) => {
                item.kept = true;
                item.error = Some(format!("Could not read file: {e}"));
                items.push(item);
                continue;
            }
        };
        let duration = crate::evtc_parser::parse_full_fight_duration(&bytes)
            .or_else(|| crate::evtc_parser::parse_duration(&bytes));
        let Some(duration) = duration else {
            item.kept = true;
            item.error = Some("Could not determine the fight duration; left in place.".to_string());
            items.push(item);
            continue;
        };
        item.duration_sec = Some(duration);

        if duration <= 0.0 || duration >= cfg.min_log_seconds {
            let _ = clear_min_fight_skipped(app, &path);
            item.kept = true;
            item.error = Some(if duration >= cfg.min_log_seconds {
                "No longer short; marker cleared.".to_string()
            } else {
                "Invalid duration; marker kept.".to_string()
            });
            items.push(item);
            continue;
        }

        match delete_short_log_file(&path, &root) {
            Ok(()) => {
                if let Err(e) = clear_min_fight_skipped(app, &path) {
                    item.error = Some(format!("Deleted, but marker cleanup failed: {e}"));
                }
                item.deleted = true;
            }
            Err(e) => {
                item.kept = true;
                item.error = Some(format!("Could not delete: {e}"));
            }
        }
        items.push(item);
    }

    let deleted = items.iter().filter(|i| i.deleted).count() as u32;
    let kept = items.iter().filter(|i| i.kept && !i.deleted).count() as u32;
    let failed = items.iter().filter(|i| !i.deleted && !i.kept).count() as u32;
    Ok(MinFightDeleteResult {
        requested,
        deleted,
        kept,
        failed,
        items,
    })
}

#[tauri::command]
pub async fn delete_min_fight_logs(app: AppHandle) -> Result<MinFightDeleteResult, String> {
    let app_handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || delete_min_fight_logs_sync(&app_handle))
        .await
        .map_err(|e| format!("Min-fight deletion failed: {e}"))?
}

#[allow(dead_code)]
fn build_missing_batch(
    ready: Vec<MissingLogItem>,
    options: &MissingStartOptions,
) -> (Vec<MissingBatchItem>, u32, u32) {
    let mut items = Vec::with_capacity(ready.len());
    let mut excluded_convergences = 0u32;
    let excluded_min_fight = 0u32;

    for item in ready {
        let mut status = MissingBatchStatus::Queued;
        let mut error = None;

        if options.exclude_convergences && is_convergence_like(&item) {
            status = MissingBatchStatus::Excluded;
            error = Some("Convergence".to_string());
            excluded_convergences += 1;
        }

        // Min-fight is not filtered here. The item stays queued and the upload
        // worker checks its duration immediately before uploading, so Start does
        // not need to read/parse every log first.
        items.push(MissingBatchItem {
            path: item.path,
            name: item.name,
            relativePath: item.relativePath,
            sizeBytes: item.sizeBytes,
            modifiedMs: item.modifiedMs,
            status,
            error,
            check_min_fight: options.check_min_fight,
        });
    }

    (items, excluded_convergences, excluded_min_fight)
}

fn queue_state(path: &str) -> Option<String> {
    crate::uploader::queue_entries()
        .into_iter()
        .find(|(p, _)| p == path)
        .map(|(_, state)| state)
}

/// Wait until a log leaves the live queue (finished/skipped/failed), so a missing
/// batch never races the normal upload loop for the same file. Returns false on
/// timeout; the caller skips the file rather than spawning a duplicate.
async fn wait_for_queue_exit(path: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match queue_state(path).as_deref() {
            Some("queued") | Some("active") => {}
            _ => return true,
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn start_missing_batch(
    app: AppHandle,
    items: Vec<MissingBatchItem>,
    delete_min_fight: bool,
) {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .build()
        .unwrap_or_default();

    for item in items {
        if item.status != MissingBatchStatus::Queued {
            continue;
        }
        // Wait for the global pause before each file. An in-flight upload is
        // allowed to finish; the next one waits for Resume.
        while crate::uploader::is_upload_paused() {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }

        // If the normal upload loop already picked this file up, wait for it
        // instead of spawning a second upload for the same log.
        if queue_state(&item.path).as_deref().is_some_and(|s| s == "queued" || s == "active") {
            if !wait_for_queue_exit(&item.path, Duration::from_secs(600)).await {
                // Give up on a stuck queue entry rather than duplicate it.
                continue;
            }
            // It finished (or was skipped/failed) under the normal pipeline;
            // upload-status already updated the batch row.
            continue;
        }

        let handle = crate::uploader::spawn_upload(
                    &app,
                    &client,
                    std::path::PathBuf::from(&item.path),
                    false, // missing batches must honor Min fight seconds
                    item.check_min_fight,
                    delete_min_fight,
                )
                .await;
        let _ = handle.await;
    }
}

#[tauri::command]
pub async fn start_missing_uploads(
    app: AppHandle,
    options: MissingStartOptions,
) -> Result<MissingStartResult, String> {
    let app_handle = app.clone();
        let scan_app = app_handle.clone();
        let effective_check_min_fight = options.check_min_fight || options.delete_min_fight;
        let scan_options = MissingScanOptions {
            exclude_convergences: options.exclude_convergences,
            // When the user disabled min-fight checking, logs skipped earlier are
            // eligible again. When deletion is requested, include the hidden short
            // logs so this batch can remove them instead of skipping them.
            include_min_fight_skipped: !effective_check_min_fight || options.delete_min_fight,
        };
    let snapshot = tauri::async_runtime::spawn_blocking(move || {
        scan_snapshot_for_app(&scan_app, 0, usize::MAX, scan_options)
    })
    .await
    .map_err(|e| format!("Missing-log scan failed: {e}"))?
    .map_err(|e| e)?;

    let requested = snapshot.missingCount;
    // The scan applies the convergence filter; min-fight is deliberately
    // not filtered there. Each queued item carries check_min_fight and the
    // upload worker inspects its duration immediately before uploading, so
    // Start does not need to read/parse every log first.
    let items: Vec<MissingBatchItem> = snapshot
        .items
        .into_iter()
        .filter(|item| item.status == MissingStatus::Ready)
        .map(|item| MissingBatchItem {
            path: item.path,
            name: item.name,
            relativePath: item.relativePath,
            sizeBytes: item.sizeBytes,
            modifiedMs: item.modifiedMs,
            status: MissingBatchStatus::Queued,
            error: None,
            check_min_fight: effective_check_min_fight,
                    })
                    .collect();
    let enqueued = items.len() as u32;
    let excluded_convergences = snapshot.excludedConvergences;
    let excluded_min_fight = snapshot.excludedMinFight;
    let paused = crate::uploader::is_upload_paused();

    if enqueued > 0 {
        let batch_items = items.clone();
        tauri::async_runtime::spawn(async move {
            start_missing_batch(app_handle, batch_items, options.delete_min_fight).await;
        });
    }

    Ok(MissingStartResult {
        requested,
        enqueued,
        alreadyQueued: 0,
        paused,
        error: None,
        items,
        excludedConvergences: excluded_convergences,
        excludedMinFight: excluded_min_fight,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "missing-logs-test-{}-{}-{}",
            std::process::id(),
            name,
            now_ms()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write(path: &std::path::Path, contents: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_with_options(
        root: &Path,
        history: &[&str],
        queue: &[(&str, &str)],
        now: u64,
        stability: u64,
        offset: usize,
        limit: usize,
        options: MissingScanOptions,
    ) -> MissingLogsSnapshot {
        let history_set: HashSet<String> = history.iter().map(|p| p.to_string()).collect();
        let queue_entries: Vec<(String, String)> = queue
            .iter()
            .map(|(path, state)| (path.to_string(), state.to_string()))
            .collect();
        scan_missing_logs_filtered_sync(
            root,
            &history_set,
            &queue_entries,
            now,
            stability,
            offset,
            limit,
            options,
        )
        .unwrap()
    }

    fn scan_with(
        root: &Path,
        history: &[&str],
        queue: &[(&str, &str)],
        now: u64,
        stability: u64,
        offset: usize,
        limit: usize,
    ) -> MissingLogsSnapshot {
        let history_set: HashSet<String> = history.iter().map(|p| p.to_string()).collect();
        let queue_entries: Vec<(String, String)> = queue
            .iter()
            .map(|(path, state)| (path.to_string(), state.to_string()))
            .collect();
        scan_missing_logs_sync(
            root,
            &history_set,
            &queue_entries,
            now,
            stability,
            offset,
            limit,
        )
        .unwrap()
    }

    fn scan(
        root: &Path,
        history: &[&str],
        queue: &[(&str, &str)],
        limit: usize,
    ) -> MissingLogsSnapshot {
        scan_with(root, history, queue, now_ms(), 0, 0, limit)
    }

    #[test]
    fn filters_extensions_empty_files_and_future_files() {
        let root = temp_dir("filters");
        write(&root.join("one.zevtc"), "x");
        write(&root.join("TWO.EvTc"), "x");
        write(&root.join("sub/nested.evtc"), "x");
        write(&root.join("ignored.txt"), "x");
        write(&root.join("empty.evtc"), "");

        let before = now_ms();
        std::thread::sleep(std::time::Duration::from_millis(5));
        write(&root.join("future.zevtc"), "x");
        let snapshot = scan_with(&root, &[], &[], before, 0, 0, 20);
        // one + TWO + nested; ignored/empty are not logs, future is newer than `before`.
        assert_eq!(snapshot.totalLogs, 3);
        assert_eq!(snapshot.missingCount, 3);
        assert_eq!(snapshot.items.len(), 3);
        assert!(!snapshot
            .items
            .iter()
            .any(|item| item.name == "future.zevtc"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn history_queue_and_ready_statuses() {
        let root = temp_dir("statuses");
        let done = root.join("done.zevtc");
        let queued = root.join("queued.zevtc");
        let active = root.join("active.zevtc");
        let ready = root.join("ready.zevtc");
        write(&done, "x");
        write(&queued, "x");
        write(&active, "x");
        write(&ready, "x");

        let snapshot = scan(
            &root,
            &[done.to_str().unwrap()],
            &[
                (queued.to_str().unwrap(), "queued"),
                (active.to_str().unwrap(), "active"),
            ],
            10,
        );
        assert_eq!(snapshot.totalLogs, 4);
        assert_eq!(snapshot.missingCount, 3);
        assert_eq!(snapshot.readyCount, 1);
        assert_eq!(snapshot.queuedCount, 1);
        assert_eq!(snapshot.activeCount, 1);

        let statuses: HashMap<&str, MissingStatus> = snapshot
            .items
            .iter()
            .map(|item| (item.name.as_str(), item.status.clone()))
            .collect();
        assert_eq!(statuses.get("ready.zevtc"), Some(&MissingStatus::Ready));
        assert_eq!(statuses.get("queued.zevtc"), Some(&MissingStatus::Queued));
        assert_eq!(statuses.get("active.zevtc"), Some(&MissingStatus::Active));
        assert!(!statuses.contains_key("done.zevtc"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
        fn processing_queue_entries_are_active_not_ready() {
            let root = temp_dir("processing-status");
            let log = root.join("processing.zevtc");
            write(&log, "x");

            let snapshot = scan(&root, &[], &[(log.to_str().unwrap(), "processing")], 10);
            assert_eq!(snapshot.missingCount, 1);
            assert_eq!(snapshot.readyCount, 0);
            assert_eq!(snapshot.activeCount, 1);
            assert_eq!(snapshot.items[0].status, MissingStatus::Active);
            let _ = fs::remove_dir_all(&root);
        }

        #[test]
        fn pagination_returns_complete_pages() {
        let root = temp_dir("pages");
        for index in 0..5 {
            write(&root.join(format!("{index:02}.zevtc")), "x");
        }
        let now = now_ms();
        let first = scan_with(&root, &[], &[], now, 0, 0, 2);
        assert_eq!(first.items.len(), 2);
        assert!(first.hasMore);

        let second = scan_with(&root, &[], &[], now, 0, 2, 2);
        assert_eq!(second.items.len(), 2);
        assert!(second.hasMore);

        let third = scan_with(&root, &[], &[], now, 0, 4, 2);
        assert_eq!(third.items.len(), 1);
        assert!(!third.hasMore);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_filters_convergences_but_not_min_fight() {
        fn minimal_evtc(start_ms: u64, end_ms: u64) -> Vec<u8> {
            let mut data = vec![0u8; 15];
            data[0..4].copy_from_slice(b"EVTC");
            data[12] = 0;
            data.extend_from_slice(&0u32.to_le_bytes());
            data.extend_from_slice(&0u32.to_le_bytes());
            let mut start = vec![0u8; 64];
            start[0..8].copy_from_slice(&start_ms.to_le_bytes());
            start[54] = 1;
            let mut end = vec![0u8; 64];
            end[0..8].copy_from_slice(&end_ms.to_le_bytes());
            end[54] = 2;
            data.extend_from_slice(&start);
            data.extend_from_slice(&end);
            data
        }

        let root = temp_dir("scan-filters");
        fs::create_dir_all(root.join("Zone")).unwrap();
        fs::create_dir_all(root.join("Convergence Mount Balrior")).unwrap();
        fs::write(root.join("Zone/long.zevtc"), minimal_evtc(0, 90_000)).unwrap();
        fs::write(
            root.join("Convergence Mount Balrior/long.zevtc"),
            minimal_evtc(0, 90_000),
        )
        .unwrap();
        fs::write(root.join("Zone/short.zevtc"), minimal_evtc(0, 5_000)).unwrap();

        let snapshot = scan_with_options(
            &root,
            &[],
            &[],
            now_ms(),
            0,
            0,
            100,
            MissingScanOptions {
                exclude_convergences: true,
                include_min_fight_skipped: true,
            },
        );
        assert_eq!(snapshot.missingCount, 2);
        assert_eq!(snapshot.items.len(), 2);
        assert!(snapshot.items.iter().any(|i| i.name == "short.zevtc"));
        assert!(!snapshot
            .items
            .iter()
            .any(|i| i.relativePath.contains("Convergence")));
        assert_eq!(snapshot.excludedConvergences, 1);
        // Min-fight is not filtered here; the upload worker checks it in-flight.
        assert_eq!(snapshot.excludedMinFight, 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
        fn delete_short_log_file_refuses_outside_and_non_logs() {
            let root = temp_dir("delete-root");
            let outside = temp_dir("delete-outside");
            let inside = root.join("inside.zevtc");
            write(&inside, "x");
            let outside_log = outside.join("outside.zevtc");
            write(&outside_log, "x");

            assert!(delete_short_log_file(inside.to_str().unwrap(), root.to_str().unwrap()).is_ok());
            assert!(!inside.exists());
            assert!(delete_short_log_file(outside_log.to_str().unwrap(), root.to_str().unwrap()).is_err());
            assert!(outside_log.exists());

            let dir = root.join("folder");
            fs::create_dir_all(&dir).unwrap();
            assert!(delete_short_log_file(dir.to_str().unwrap(), root.to_str().unwrap()).is_err());
            assert!(dir.exists());

            let _ = fs::remove_dir_all(root);
            let _ = fs::remove_dir_all(outside);
        }

        #[test]
        fn missing_root_is_an_error() {
        let root = temp_dir("missing-root");
        let missing = root.join("does-not-exist");
        let history: HashSet<String> = HashSet::new();
        let queue: Vec<(String, String)> = Vec::new();
        let result = scan_missing_logs_sync(&missing, &history, &queue, now_ms(), 0, 0, 20);
        assert!(result.is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn convergence_like_matches_relative_path_or_name() {
        let item = MissingLogItem {
            path: "/logs/convergence.zevtc".into(),
            name: "convergence.zevtc".into(),
            relativePath: "Convergence Mount Balrior/convergence.zevtc".into(),
            sizeBytes: 100,
            modifiedMs: 0,
            status: MissingStatus::Ready,
        };
        assert!(is_convergence_like(&item));

        let normal = MissingLogItem {
            name: "x.zevtc".into(),
            relativePath: "Kaineng Overlook/x.zevtc".into(),
            ..item.clone()
        };
        assert!(!is_convergence_like(&normal));

        let nested = MissingLogItem { relativePath: "some/convergence/other.zevtc".into(), ..item.clone() };
        assert!(is_convergence_like(&nested));
    }

    #[test]
    fn missing_start_options_use_camel_case() {
        let options = MissingStartOptions {
            exclude_convergences: true,
            check_min_fight: false,
                        delete_min_fight: false,
                    };
        let json = serde_json::to_value(&options).unwrap();
        assert_eq!(json["excludeConvergences"], true);
        assert_eq!(json["checkMinFight"], false);
        assert_eq!(json["deleteMinFight"], false);
    }

    #[test]
    fn build_missing_batch_keeps_short_logs_for_inflight_check() {
        fn minimal_evtc(start_ms: u64, end_ms: u64) -> Vec<u8> {
            // Minimal EVTC: revision 0, no agents/skills, two statechange events
            // (1 = log start, 2 = log end) at the requested timestamps.
            let mut data = vec![0u8; 15];
            data[0..4].copy_from_slice(b"EVTC");
            data[12] = 0;
            data.extend_from_slice(&0u32.to_le_bytes()); // agent count
            data.extend_from_slice(&0u32.to_le_bytes()); // skill count
            let mut start = vec![0u8; 64];
            start[0..8].copy_from_slice(&start_ms.to_le_bytes());
            start[54] = 1; // statechange: log start
            let mut end = vec![0u8; 64];
            end[0..8].copy_from_slice(&end_ms.to_le_bytes());
            end[54] = 2; // statechange: log end
            data.extend_from_slice(&start);
            data.extend_from_slice(&end);
            data
        }

        let dir = temp_dir("min-fight-build");
        let short = dir.join("short.zevtc");
        let long = dir.join("long.zevtc");
        fs::write(&short, minimal_evtc(0, 5_000)).unwrap();
        fs::write(&long, minimal_evtc(0, 90_000)).unwrap();

        let ready = vec![
            MissingLogItem {
                path: short.to_string_lossy().into_owned(),
                name: "short.zevtc".into(),
                relativePath: "short.zevtc".into(),
                sizeBytes: 128,
                modifiedMs: 0,
                status: MissingStatus::Ready,
            },
            MissingLogItem {
                path: long.to_string_lossy().into_owned(),
                name: "long.zevtc".into(),
                relativePath: "long.zevtc".into(),
                sizeBytes: 128,
                modifiedMs: 0,
                status: MissingStatus::Ready,
            },
        ];
        let options = MissingStartOptions {
            exclude_convergences: false,
                        check_min_fight: true,
                        delete_min_fight: false,
                    };
        let (items, excluded_conv, excluded_min) = build_missing_batch(ready, &options);
        assert_eq!(excluded_conv, 0);
        assert_eq!(excluded_min, 0);
        assert_eq!(items.len(), 2);
        assert_eq!(
            items
                .iter()
                .filter(|item| item.status == MissingBatchStatus::Excluded)
                .count(),
            0
        );
        assert_eq!(
            items
                .iter()
                .filter(|item| item.status == MissingBatchStatus::Queued)
                .count(),
            2
        );
        let short = items
            .iter()
            .find(|item| item.name == "short.zevtc")
            .expect("short log must stay in the batch");
        assert!(short.check_min_fight);
        assert!(short.error.is_none());
        let long = items
            .iter()
            .find(|item| item.name == "long.zevtc")
            .expect("long log must stay in the batch");
        assert!(long.check_min_fight);
        assert!(long.error.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_missing_batch_excludes_convergences() {
        let ready = vec![
            MissingLogItem {
                path: "C:/logs/Convergence Mount Balrior/one.zevtc".into(),
                name: "one.zevtc".into(),
                relativePath: "Convergence Mount Balrior/one.zevtc".into(),
                sizeBytes: 100,
                modifiedMs: 0,
                status: MissingStatus::Ready,
            },
            MissingLogItem {
                path: "C:/logs/Kaineng Overlook/two.zevtc".into(),
                name: "two.zevtc".into(),
                relativePath: "Kaineng Overlook/two.zevtc".into(),
                sizeBytes: 200,
                modifiedMs: 0,
                status: MissingStatus::Ready,
            },
        ];
        let options = MissingStartOptions {
            exclude_convergences: true,
            check_min_fight: false,
                        delete_min_fight: false,
                    };
        let (items, excluded_conv, excluded_min) = build_missing_batch(ready, &options);
        assert_eq!(excluded_conv, 1);
        assert_eq!(excluded_min, 0);
        assert_eq!(items.len(), 2);
        assert_eq!(
            items
                .iter()
                .filter(|item| item.status == MissingBatchStatus::Excluded)
                .count(),
            1
        );
        assert_eq!(
            items
                .iter()
                .filter(|item| item.status == MissingBatchStatus::Queued)
                .count(),
            1
        );
        assert_eq!(items[0].error.as_deref(), Some("Convergence"));
    }
}
