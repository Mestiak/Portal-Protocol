// Missing-log scanner: derives logs on disk that are absent from History.
// Pure scan logic is separated from Tauri wiring so the counting/pagination rules
// are testable without a running app.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::AppHandle;

use crate::evtc_parser;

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
    pub scannedAtMs: u64,
    pub error: Option<String>,
    pub items: Vec<MissingLogItem>,
    pub hasMore: bool,
}

/// Scan a log folder and return one page of logs that are not in History.
///
/// `queue_entries` is `(path, state)` from the live upload queue; only `queued` and
/// `active` entries make a log pending. Paths are compared with the same normalization
/// the uploader/history uses (forward slashes normalized to backslashes, trimmed,
/// lowercased).
pub fn scan_missing_logs_sync(
    root: &Path,
    history_paths: &HashSet<String>,
    queue_entries: &[(String, String)],
    now_ms: u64,
    stability_ms: u64,
    offset: usize,
    limit: usize,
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
    let mut ready_count = 0u32;
    let mut queued_count = 0u32;
    let mut active_count = 0u32;
    let total_logs = log_files.len() as u32;

    for mut item in log_files {
        let normalized = crate::config::normalize_path(&item.path);
        if history.contains(&normalized) {
            continue;
        }
        let status = match queue.remove(&normalized).as_deref() {
            Some("active") => MissingStatus::Active,
            Some("queued") => MissingStatus::Queued,
            _ => MissingStatus::Ready,
        };
        match status {
            MissingStatus::Ready => ready_count += 1,
            MissingStatus::Queued => queued_count += 1,
            MissingStatus::Active => active_count += 1,
        }
        item.status = status;
        missing.push(item);
    }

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
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MissingStartOptions {
    pub exclude_convergences: bool,
    pub exclude_min_fight: bool,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn scan_snapshot_for_app(
    app: &AppHandle,
    offset: usize,
    limit: usize,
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
    let queue_entries = crate::uploader::queue_entries();
    let stability_ms = config
        .watch_stability_delay_ms
        .saturating_add(1500)
        .max(2000);
    scan_missing_logs_sync(
        &root,
        &history,
        &queue_entries,
        now_ms(),
        stability_ms,
        offset,
        limit,
    )
}

#[tauri::command]
pub async fn scan_missing_logs(app: AppHandle) -> Result<MissingLogsSnapshot, String> {
    let app_handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || scan_snapshot_for_app(&app_handle, 0, 200))
        .await
        .map_err(|e| format!("Missing-log scan failed: {e}"))?
}

#[tauri::command]
pub async fn get_missing_logs_page(
    app: AppHandle,
    offset: u32,
    limit: u32,
) -> Result<Vec<MissingLogItem>, String> {
    if limit == 0 || limit > 500 {
        return Err("Page limit must be between 1 and 500".to_string());
    }
    let app_handle = app.clone();
    let offset = offset as usize;
    let limit = limit as usize;
    let snapshot = tauri::async_runtime::spawn_blocking(move || {
        scan_snapshot_for_app(&app_handle, offset, limit)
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

fn min_fight_excluded(duration_seconds: Option<f64>, min_log_seconds: f64) -> bool {
    min_log_seconds > 0.0
        && duration_seconds
            .map(|d| d > 0.0 && d < min_log_seconds)
            .unwrap_or(false)
}

fn build_missing_batch(
    ready: Vec<MissingLogItem>,
    options: &MissingStartOptions,
    min_log_seconds: f64,
) -> (Vec<MissingBatchItem>, u32, u32) {
    let mut items = Vec::with_capacity(ready.len());
    let mut excluded_convergences = 0u32;
    let mut excluded_min_fight = 0u32;

    for item in ready {
        let mut status = MissingBatchStatus::Queued;
        let mut error = None;

        if options.exclude_convergences && is_convergence_like(&item) {
            status = MissingBatchStatus::Excluded;
            error = Some("Convergence".to_string());
            excluded_convergences += 1;
        } else if options.exclude_min_fight && min_log_seconds > 0.0 {
            if let Ok(bytes) = fs::read(&item.path) {
                let duration = evtc_parser::parse_full_fight_duration(&bytes)
                    .or_else(|| evtc_parser::parse_duration(&bytes));
                if min_fight_excluded(duration, min_log_seconds) {
                    status = MissingBatchStatus::Excluded;
                    error = Some(format!(
                        "Min fight: {:.1}s (limit {:.0}s)",
                        duration.unwrap_or(0.0),
                        min_log_seconds
                    ));
                    excluded_min_fight += 1;
                }
            }
        }

        items.push(MissingBatchItem {
            path: item.path,
            name: item.name,
            relativePath: item.relativePath,
            sizeBytes: item.sizeBytes,
            modifiedMs: item.modifiedMs,
            status,
            error,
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

async fn start_missing_batch(app: AppHandle, items: Vec<MissingBatchItem>) {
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
    let snapshot = tauri::async_runtime::spawn_blocking(move || {
        scan_snapshot_for_app(&scan_app, 0, usize::MAX)
    })
    .await
    .map_err(|e| format!("Missing-log scan failed: {e}"))?
    .map_err(|e| e)?;

    let requested = snapshot.missingCount;
    let cfg = crate::config::load_config(&app_handle);
    let ready: Vec<MissingLogItem> = snapshot
        .items
        .into_iter()
        .filter(|item| item.status == MissingStatus::Ready)
        .collect();

    let (items, excluded_convergences, excluded_min_fight) =
        build_missing_batch(ready, &options, cfg.min_log_seconds);
    let enqueued = items
        .iter()
        .filter(|item| item.status == MissingBatchStatus::Queued)
        .count() as u32;
    let paused = crate::uploader::is_upload_paused();

    if enqueued > 0 {
        let batch_items = items.clone();
        tauri::async_runtime::spawn(async move {
            start_missing_batch(app_handle, batch_items).await;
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
    fn min_fight_threshold_boundaries() {
        assert!(min_fight_excluded(Some(11.999), 12.0));
        assert!(!min_fight_excluded(Some(12.0), 12.0));
        assert!(min_fight_excluded(Some(1.0), 2.0));
        assert!(!min_fight_excluded(Some(2.0), 2.0));
        assert!(!min_fight_excluded(None, 12.0));
        assert!(!min_fight_excluded(Some(0.0), 12.0));
    }

    #[test]
    fn missing_start_options_use_camel_case() {
        let options = MissingStartOptions {
            exclude_convergences: true,
            exclude_min_fight: false,
        };
        let json = serde_json::to_value(&options).unwrap();
        assert_eq!(json["excludeConvergences"], true);
        assert_eq!(json["excludeMinFight"], false);
    }

    #[test]
    fn build_missing_batch_excludes_short_logs() {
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
            exclude_min_fight: true,
        };
        let (items, excluded_conv, excluded_min) = build_missing_batch(ready, &options, 60.0);
        assert_eq!(excluded_conv, 0);
        assert_eq!(excluded_min, 1);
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
        assert!(items[0]
            .error
            .as_deref()
            .unwrap_or("")
            .starts_with("Min fight:"));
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
            exclude_min_fight: false,
        };
        let (items, excluded_conv, excluded_min) = build_missing_batch(ready, &options, 0.0);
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
