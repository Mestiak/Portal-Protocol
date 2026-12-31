// Portal Protocol - Log Uploader & Log Manager Suite
// Copyright (C) 2026 Mestiak
// Licensed under MIT License

use crate::config::{get_config_dir, AppConfig, DiscordWebhook};
use chrono::Utc;
use reqwest::multipart;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Duration;
use tauri::Manager;
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::Sender;

use crate::evtc_parser;

// ─── Global upload pause gate ───────────────────────────────────────────────
// Pause only blocks NEW promotions off the queue (Approach A: in-flight uploads
// keep running). Mirrors BACKFILL_PAUSED's pattern (OnceLock<AtomicBool>).
static UPLOAD_PAUSED: OnceLock<AtomicBool> = OnceLock::new();
fn upload_paused() -> bool {
    UPLOAD_PAUSED
        .get_or_init(|| AtomicBool::new(false))
        .load(Ordering::Relaxed)
}

// ─── Per-upload cancellation ─────────────────────────────────────────────────
// File paths the user has asked to cancel. Checked by `upload_file` at phase
// boundaries so a cancelled upload bails out instead of finishing.
static CANCELLED_UPLOADS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
fn cancelled_set() -> &'static Mutex<HashSet<String>> {
    CANCELLED_UPLOADS.get_or_init(|| Mutex::new(HashSet::new()))
}
pub fn mark_cancelled(file_path: String) {
    cancelled_set().lock().unwrap().insert(file_path);
}
pub fn is_cancelled(file_path: &str) -> bool {
    cancelled_set().lock().unwrap().contains(file_path)
}
pub fn clear_cancelled(file_path: &str) {
    cancelled_set().lock().unwrap().remove(file_path);
}

// ─── Global manual upload sender (for retry_upload) ──────────────────────────
static MANUAL_TX: OnceLock<Sender<PathBuf>> = OnceLock::new();
pub fn set_manual_tx(tx: Sender<PathBuf>) {
    let _ = MANUAL_TX.set(tx);
}
pub fn manual_tx() -> Option<Sender<PathBuf>> {
    MANUAL_TX.get().cloned()
}

pub fn is_upload_paused() -> bool {
    upload_paused()
}

/// Snapshot the live queue as `(path, state)` pairs for the missing-log scanner.
/// Keeps QueueItem private to uploader.rs while letting the scanner classify
/// queued/active logs as pending instead of ready.
pub(crate) fn queue_entries() -> Vec<(String, String)> {
    queue_snapshot()
        .into_iter()
        .map(|item| (item.file_path, item.state))
        .collect()
}

// ─── Live concurrency gate ───────────────────────────────────────────────────
// Re-readable at runtime so changing max_concurrent_uploads in Settings takes
// effect without an app restart.
static CONCURRENCY_SEM: OnceLock<Mutex<Option<Arc<tokio::sync::Semaphore>>>> = OnceLock::new();
pub fn set_concurrency(max: usize) {
    let sem = if max == 0 {
        None
    } else {
        Some(Arc::new(tokio::sync::Semaphore::new(max)))
    };
    *CONCURRENCY_SEM
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap() = sem;
}
fn concurrency_sem() -> Option<Arc<tokio::sync::Semaphore>> {
    CONCURRENCY_SEM
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|g| g.clone())
}

static UPLOAD_QUEUE: OnceLock<Mutex<Vec<QueueItem>>> = OnceLock::new();
#[derive(Clone, serde::Serialize)]
struct QueueItem {
    file_path: String,
    file_name: String,
    state: String, // "queued" | "active" | "done" | "skipped" | "failed" | "onhold" | "processing"
}

/// Map a final UploadRecord status to the queue badge outcome.
fn outcome_from_status(status: &str) -> UploadOutcome {
    match status {
        "Completed" | "Duplicate" => UploadOutcome::Completed,
        "Processing" => UploadOutcome::Processing,
        "On Hold" => UploadOutcome::OnHold,
        _ => UploadOutcome::Failed,
    }
}

/// Final outcome of one upload, used to render the correct queue badge after
/// `upload_file` returns. Early exits and the normal end of the function both
/// produce one of these so a failed upload never looks like a finished success.
enum UploadOutcome {
    Completed,
    Failed,
    Skipped,
    OnHold,
    Processing,
    Cancelled,
}

fn queue_snapshot() -> Vec<QueueItem> {
    let guard = UPLOAD_QUEUE
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap();
    guard.clone()
}

fn queue_upsert(item: QueueItem) {
    let map = UPLOAD_QUEUE.get_or_init(|| Mutex::new(Vec::new()));
    let mut g = map.lock().unwrap();
    let overflow = g.len() > 500;
    if let Some(existing) = g.iter_mut().find(|i| i.file_path == item.file_path) {
        existing.state = item.state;
        existing.file_name = item.file_name;
    } else {
        g.push(item);
    }
    if overflow {
        let keep = g.len() - 500;
        g.drain(0..keep);
    }
}

fn queue_remove(file_path: &str) {
    let map = UPLOAD_QUEUE.get_or_init(|| Mutex::new(Vec::new()));
    let mut g = map.lock().unwrap();
    g.retain(|i| i.file_path != file_path);
}

/// Mark a finished upload as "done" and KEEP it in the live queue for a short
/// retention window, so the drawer shows the full batch the user dragged instead
/// of completed logs vanishing the instant they finish (user reported 2 of 5
/// dragged logs were invisible — they'd already completed and been removed).
/// After the window we prune it — but only if it's STILL "done", so a re-drag
/// during retention (state flipped back to queued/active) survives the prune.
fn queue_mark_done(fp: &str, app: &AppHandle) {
    {
        let map = UPLOAD_QUEUE.get_or_init(|| Mutex::new(Vec::new()));
        let mut g = map.lock().unwrap();
        if let Some(it) = g.iter_mut().find(|i| i.file_path == fp) {
            it.state = "done".into();
        } else {
            g.push(QueueItem {
                file_path: fp.to_string(),
                file_name: String::new(),
                state: "done".into(),
            });
        }
    }
    emit_queue(app);
    let fp = fp.to_string();
    let emit_app = app.clone();
    schedule_queue_prune(fp, emit_app);
}

/// Like `queue_mark_done`, but for a log we skipped (already in History): keep it
/// visible in the drawer as "skipped" for the retention window instead of deleting
/// it instantly — the user dragged it and deserves to SEE the skip.
fn queue_mark_skipped(fp: &str, app: &AppHandle) {
    {
        let map = UPLOAD_QUEUE.get_or_init(|| Mutex::new(Vec::new()));
        let mut g = map.lock().unwrap();
        if let Some(it) = g.iter_mut().find(|i| i.file_path == fp) {
            it.state = "skipped".into();
        } else {
            g.push(QueueItem {
                file_path: fp.to_string(),
                file_name: String::new(),
                state: "skipped".into(),
            });
        }
    }
    emit_queue(app);
    let fp = fp.to_string();
    let emit_app = app.clone();
    schedule_queue_prune(fp, emit_app);
}

/// Mark a terminal upload failure. Keeps the row in the drawer so the user sees
/// the retry button/error instead of the upload silently disappearing.
fn queue_mark_failed(fp: &str, app: &AppHandle) {
    {
        let map = UPLOAD_QUEUE.get_or_init(|| Mutex::new(Vec::new()));
        let mut g = map.lock().unwrap();
        if let Some(it) = g.iter_mut().find(|i| i.file_path == fp) {
            it.state = "failed".into();
        } else {
            g.push(QueueItem {
                file_path: fp.to_string(),
                file_name: String::new(),
                state: "failed".into(),
            });
        }
    }
    emit_queue(app);
    let fp = fp.to_string();
    let emit_app = app.clone();
    schedule_queue_prune(fp, emit_app);
}

/// Mark an upload parked by an outage/retryable condition (On Hold).
fn queue_mark_onhold(fp: &str, app: &AppHandle) {
    {
        let map = UPLOAD_QUEUE.get_or_init(|| Mutex::new(Vec::new()));
        let mut g = map.lock().unwrap();
        if let Some(it) = g.iter_mut().find(|i| i.file_path == fp) {
            it.state = "onhold".into();
        } else {
            g.push(QueueItem {
                file_path: fp.to_string(),
                file_name: String::new(),
                state: "onhold".into(),
            });
        }
    }
    emit_queue(app);
    let fp = fp.to_string();
    let emit_app = app.clone();
    schedule_queue_prune(fp, emit_app);
}

/// Mark a log still waiting for Elite Insights server-side (dps.report accepted
/// but JSON not ready yet). The upload itself succeeded, so the row is blue and
/// labeled Processing, not Failed.
fn queue_mark_processing(fp: &str, app: &AppHandle) {
    {
        let map = UPLOAD_QUEUE.get_or_init(|| Mutex::new(Vec::new()));
        let mut g = map.lock().unwrap();
        if let Some(it) = g.iter_mut().find(|i| i.file_path == fp) {
            it.state = "processing".into();
        } else {
            g.push(QueueItem {
                file_path: fp.to_string(),
                file_name: String::new(),
                state: "processing".into(),
            });
        }
    }
    emit_queue(app);
    let fp = fp.to_string();
    let emit_app = app.clone();
    schedule_queue_prune(fp, emit_app);
}

/// Apply an `UploadOutcome` to the live queue so the badge always matches what
/// happened: success -> Completed, server-side processing -> Processing,
/// retryable outage -> On Hold, skipped -> Skipped, failure -> Failed.
fn finish_queue(fp: &str, app: &AppHandle, outcome: UploadOutcome) {
    match outcome {
        UploadOutcome::Completed => queue_mark_done(fp, app),
        UploadOutcome::Processing => queue_mark_processing(fp, app),
        UploadOutcome::OnHold => queue_mark_onhold(fp, app),
        UploadOutcome::Skipped => queue_mark_skipped(fp, app),
        UploadOutcome::Failed => queue_mark_failed(fp, app),
        UploadOutcome::Cancelled => queue_remove(fp),
    }
}

// Emit a small queue-status event so the UI re-renders without polling.
fn emit_queue(app: &AppHandle) {
    let _ = app.emit(
        "queue-status",
        serde_json::json!({
            "paused": upload_paused(),
            "items": queue_snapshot(),
        }),
    );
}

// Keep finished ("done") / skipped ("skipped") queue entries visible long enough
// for the user to actually SEE the whole batch they dragged. The original 6s window
// pruned completed and already-in-history logs before the user could open the drawer,
// so a batch looked incomplete. We also hold an entry while ANY upload in the batch is
// still queued/active, so the full set stays visible until everything settles, then a
// grace period before pruning. A max-hold cap prevents indefinite retention when the
// app is continuously uploading (e.g. an always-active watch folder).
const QUEUE_RETENTION_MS: u64 = 30000;
const QUEUE_MAX_HOLD_TICKS: u32 = 4; // ~2min ceiling regardless of live uploads

fn schedule_queue_prune(fp: String, app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut ticks = 0u32;
        loop {
            tokio::time::sleep(Duration::from_millis(QUEUE_RETENTION_MS)).await;
            ticks += 1;
            let (still_terminal, has_live) = {
                let g = UPLOAD_QUEUE
                    .get_or_init(|| Mutex::new(Vec::new()))
                    .lock()
                    .unwrap();
                let st = g
                    .iter()
                    .find(|i| i.file_path == fp)
                    .map(|i| i.state.clone());
                let live = g.iter().any(|i| i.state == "queued" || i.state == "active");
                (st, live)
            };
            match still_terminal {
                // Still terminal; prune once the batch is idle OR we hit the hard cap.
                Some(s)
                                    if matches!(s.as_str(), "done" | "skipped" | "failed" | "onhold") => {
                    if !has_live || ticks >= QUEUE_MAX_HOLD_TICKS {
                        queue_remove(&fp);
                        emit_queue(&app);
                    } else {
                        continue; // batch still in flight — keep the full set visible
                    }
                }
                // Already removed (re-dragged, deleted, etc.) — nothing to do.
                _ => {}
            }
            return;
        }
    });
}

/// Re-emit a single upload-status so the UI shows a "Skipped (already in History)"
/// card, then drop it from the live queue. Lets the user SEE that we skipped rather
/// than silently dropping — critical because the drop handler would otherwise hide it.
fn emit_skipped(app: &AppHandle, file_path: &str, file_name: &str) {
    let rec = UploadRecord {
        file_name: file_name.to_string(),
        file_path: file_path.to_string(),
        timestamp: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        status: "Skipped".to_string(),
        stage: Some("skipped-history".to_string()),
        url: None,
        boss_name: None,
        success: None,
        duration: None,
        is_cm: None,
        cm_verified: None,
        is_lcm: None,
        is_quick_play: None,
        num_players: None,
        players: None,
        error_msg: Some("Already in History — skipped.".to_string()),
        boss_hp_left: None,
        ca_arms: None,
        twin_largos: None,
        eyes: None,
        voice_claw: None,
        aetherblade: None,
        diagnostics: None,
        is_convergence: None,
        is_wvw: None,
        wvw_enemy_count: None,
        recorded_account: None,
        recorded_at: None,
        boss_duration: None,
        group_dps: None,
        kaineng_phases: None,
        ..Default::default()
    };
    let _ = app.emit("upload-status", rec);
    // Keep it visible in the drawer as "skipped" (pruned after retention) instead
    // of deleting it instantly — the whole point is the user should SEE the skip.
    queue_mark_skipped(file_path, app);
}

/// True if this exact log file already exists in the persisted History.
/// Used at the queue gate so re-drops of an already-uploaded log are skipped,
/// not re-uploaded to dps.report.
fn already_in_history(file_path: &str) -> bool {
    use crate::config::history_file_set;
    let normalized = crate::config::normalize_path(file_path);
    history_file_set()
        .map(|g| g.contains(&normalized))
        .unwrap_or(false)
}

#[tauri::command]
/// Pause all active and queued uploads globally.
pub fn pause_uploads(app: AppHandle) -> Result<(), String> {
    UPLOAD_PAUSED
        .get_or_init(|| AtomicBool::new(false))
        .store(true, Ordering::Relaxed);
    let mut cfg = crate::config::load_config(&app);
    cfg.upload_paused = true;
    let _ = crate::config::save_config(&app, &cfg);
    emit_queue(&app);
    Ok(())
}

#[tauri::command]
/// Cancel a queued/active upload by file path.
pub fn cancel_upload(app: AppHandle, file_path: String) -> Result<(), String> {
    mark_cancelled(file_path.clone());
    queue_remove(&file_path);
    emit_queue(&app);
    Ok(())
}

#[tauri::command]
/// Resume paused uploads.
pub fn resume_uploads(app: AppHandle) -> Result<(), String> {
    UPLOAD_PAUSED
        .get_or_init(|| AtomicBool::new(false))
        .store(false, Ordering::Relaxed);
    let mut cfg = crate::config::load_config(&app);
    cfg.upload_paused = false;
    let _ = crate::config::save_config(&app, &cfg);
    emit_queue(&app);
    Ok(())
}

#[tauri::command]
/// Re-enqueue a previously cancelled/failed upload.
pub fn retry_upload(file_path: String) -> Result<(), String> {
    if let Some(tx) = manual_tx() {
        let path = PathBuf::from(&file_path);
        tx.try_send(path).map_err(|e| e.to_string())?;
        Ok(())
    } else {
        Err("upload loop not ready".into())
    }
}

#[tauri::command]
/// Returns the current upload queue as JSON for the frontend.
pub fn get_upload_queue() -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({
        "paused": upload_paused(),
        "items": queue_snapshot(),
    }))
}

/// Global dps.report outage flag. Set `true` when `check_dps_report_status()`
/// reports dps.report as down (502/503/err). While `true`, freshly-queued uploads
/// are parked as `On Hold` BEFORE hitting the network — so a confirmed outage never
/// triggers a wave of doomed 502s. It's a soft hint only: any upload already in
/// flight keeps its existing per-response 5xx→On Hold + exponential-backoff self-heal
/// (Approach A), so we never double-park or lose a file. Relaxed ordering is fine —
/// this is a lagging indicator, not a synchronization primitive.
static DPS_REPORT_DOWN: OnceLock<AtomicBool> = OnceLock::new();
static CONSECUTIVE_5XX: OnceLock<AtomicU32> = OnceLock::new();
pub fn consecutive_5xx() -> u32 {
    CONSECUTIVE_5XX
        .get_or_init(|| AtomicU32::new(0))
        .load(std::sync::atomic::Ordering::Relaxed)
}
pub fn incr_consecutive_5xx() -> u32 {
    CONSECUTIVE_5XX
        .get_or_init(|| AtomicU32::new(0))
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        + 1
}
pub fn reset_consecutive_5xx() {
    CONSECUTIVE_5XX
        .get_or_init(|| AtomicU32::new(0))
        .store(0, std::sync::atomic::Ordering::Relaxed);
}
fn dps_report_down() -> bool {
    DPS_REPORT_DOWN
        .get_or_init(|| AtomicBool::new(false))
        .load(Ordering::Relaxed)
}
/// Mark dps.report as down (skips uploads, shows offline banner).
pub fn set_dps_report_down(v: bool) {
    let was = dps_report_down();
    DPS_REPORT_DOWN
        .get_or_init(|| AtomicBool::new(false))
        .store(v, Ordering::Relaxed);
    // On recovery (down -> up), drain any webhooks that were queued while dps.report
    // was unreachable, so an outage never silently drops a Discord post (Phase A).
    if was && !v {
        if let Some(app) = APP_HANDLE.get() {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                drain_webhook_recovery_on_recovery(app).await;
            });
        }
    }
}

/// Global AppHandle captured in `setup()`, so sync code can spawn async recovery tasks.
static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();
/// Store the Tauri AppHandle globally so background tasks can emit events.
pub fn set_app_handle(app: AppHandle) {
    let _ = APP_HANDLE.set(app);
}

/// Mirror of `DPS_REPORT_DOWN` for dps.report's backup domain `b.dps.report`.
/// When the primary is confirmed down but the backup is reachable, uploads route
/// to `b.dps.report` instead of parking as On Hold. The flag is only set on a clear
/// outage (502/503/network), like the primary, so transient blips don't flip routing.
static BACKUP_DPS_DOWN: OnceLock<AtomicBool> = OnceLock::new();
fn backup_dps_down() -> bool {
    BACKUP_DPS_DOWN
        .get_or_init(|| AtomicBool::new(false))
        .load(Ordering::Relaxed)
}
/// Mark backup dps.report (b.dps.report) as down.
pub fn set_backup_dps_down(v: bool) {
    BACKUP_DPS_DOWN
        .get_or_init(|| AtomicBool::new(false))
        .store(v, Ordering::Relaxed);
}

/// A pending Discord webhook re-send, queued when a log couldn't post because
/// dps.report was down (the upload went "On Hold" / offline, so the normal inline
/// webhook dispatch at upload-completion never ran). On dps.report recovery we
/// drain this and re-fire, so a webhook is never silently dropped by an outage.
/// Persisted to `webhook_queue.jsonl` in the config dir (see
/// `save_webhook_recovery` / `load_webhook_recovery`), so a mid-outage app
/// restart no longer loses queued posts — they drain on next launch.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct WebhookRecoveryItem {
    file_name: String,
    webhook_id: String,
    record: UploadRecord,
    mention: Option<String>,
}
pub(crate) static WEBHOOK_RECOVERY: OnceLock<Mutex<Vec<WebhookRecoveryItem>>> = OnceLock::new();

/// Path of the persisted recovery queue (`webhook_queue.jsonl`).
fn webhook_queue_path(app: &AppHandle) -> PathBuf {
    let mut p = get_config_dir(app);
    p.push("webhook_queue.jsonl");
    p
}

/// Persist the in-memory recovery queue to disk (best-effort; never blocks dispatch).
fn save_webhook_recovery(app: &AppHandle) {
    let snapshot = {
        let q = WEBHOOK_RECOVERY.get_or_init(|| Mutex::new(Vec::new()));
        match q.lock() {
            Ok(g) => g.clone(),
            Err(_) => return,
        }
    };
    let path = webhook_queue_path(app);
    if let Ok(s) = serde_json::to_string(&snapshot) {
        let _ = crate::config::write_atomic(&path, s.as_bytes());
    }
}

/// Load the persisted queue back into memory on startup. Called once at launch
/// (after config dir is known) so queued posts survive a restart and drain on recovery.
pub fn load_webhook_recovery(app: &AppHandle) {
    let path = webhook_queue_path(app);
    if let Ok(content) = fs::read_to_string(&path) {
        if let Ok(items) = serde_json::from_str::<Vec<WebhookRecoveryItem>>(&content) {
            let q = WEBHOOK_RECOVERY.get_or_init(|| Mutex::new(Vec::new()));
            if let Ok(mut g) = q.lock() {
                *g = items;
            }
        }
    }
}

/// Queue a webhook for re-send once dps.report is back. Dedupes on (file_name, webhook_id)
/// so repeated On-Hold retries of the same log don't stack duplicate pending posts.
fn enqueue_webhook_recovery(
    app: Option<&AppHandle>,
    file_name: &str,
    wh: &DiscordWebhook,
    record: &UploadRecord,
) {
    let q = WEBHOOK_RECOVERY.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut guard) = q.lock() {
        if !guard
            .iter()
            .any(|i| i.file_name == file_name && i.webhook_id == wh.id)
        {
            guard.push(WebhookRecoveryItem {
                file_name: file_name.to_string(),
                webhook_id: wh.id.clone(),
                record: record.clone(),
                mention: wh.mention.clone(),
            });
            // Persist so a mid-outage app restart doesn't lose the queued post.
            drop(guard);
            if let Some(a) = app {
                save_webhook_recovery(a);
            }
        }
    }
}

/// For a log going "On Hold" (dps.report down / offline): queue every *matching* webhook
/// for re-send on recovery, and record a "queued" audit line so the Webhook Log shows the
/// post is pending rather than silently dropping it. Called from the upload 5xx / offline
/// branches — the normal inline dispatch only runs on success, so this is the gap-closer.
fn queue_webhooks_for_recovery(app: &AppHandle, config: &AppConfig, record: &UploadRecord) {
    if config.discord_webhooks.is_empty() {
        return;
    }
    for wh in &config.discord_webhooks {
        if !wh.enabled || wh.url.trim().is_empty() {
            continue;
        }
        if !webhook_matches(&wh.filters, record) {
            continue;
        }
        enqueue_webhook_recovery(Some(app), &record.file_name, wh, record);
        log_webhook_attempt(app, wh, record, true, "queued (dps.report down)", None);
    }
}
/// the queue under lock, then dispatches in place (bounded; the per-POST retry/backoff
/// in `send_discord_with_retry` handles transient Discord 5xx). Skips webhooks that were
/// disabled/removed since enqueue, logging that as a (non-delivered) audit line.
pub async fn drain_webhook_recovery_on_recovery(app: AppHandle) {
    let snapshot = {
        let q = WEBHOOK_RECOVERY.get_or_init(|| Mutex::new(Vec::new()));
        match q.lock() {
            Ok(mut guard) => guard.drain(..).collect::<Vec<_>>(),
            Err(_) => return,
        }
    };
    if snapshot.is_empty() {
        return;
    }
    // Persist the (now empty) queue, then delete the on-disk file so a later
    // reload can't re-drain stale entries.
    let _ = crate::uploader::save_webhook_recovery(&app);
    let _ = fs::remove_file(webhook_queue_path(&app));
    let config = crate::config::load_config(&app);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_default();
    for item in snapshot {
        let wh = match config
            .discord_webhooks
            .iter()
            .find(|w| w.id == item.webhook_id)
        {
            Some(w) => w,
            None => {
                log_webhook_attempt(
                    &app,
                    &DiscordWebhook {
                        id: item.webhook_id.clone(),
                        ..Default::default()
                    },
                    &item.record,
                    true,
                    "queued webhook removed before recovery",
                    None,
                );
                continue;
            }
        };
        if !wh.enabled || wh.url.trim().is_empty() {
            log_webhook_attempt(
                &app,
                wh,
                &item.record,
                true,
                "queued webhook disabled before recovery",
                None,
            );
            continue;
        }
        let delivered = send_discord_with_retry(
            &client,
            &wh.url,
            &item.record,
            build_mention_str(&wh.mention_roles, &wh.mention).as_deref(),
            wh.thread_id.as_deref(),
        )
        .await;
        log_webhook_attempt(
            &app,
            wh,
            &item.record,
            true,
            if delivered {
                "delivered (recovered)"
            } else {
                "delivery failed (recovered)"
            },
            Some(delivered),
        );
        // Reflect on the history record's pending flag.
        let mut hist = crate::config::load_history(&app);
        if let Some(rec) = hist.iter_mut().find(|r| r.file_name == item.file_name) {
            rec.discord_pending = Some(!delivered);
            let mut map = std::collections::HashMap::new();
            map.insert(rec.file_path.clone(), rec.clone());
            let _ = crate::config::merge_history_updates(&app, &map);
        }
    }
}

/// A2: manual "Resend failed webhooks" trigger. Drains the persisted recovery
/// queue (same path as auto-recovery) AND re-fires any history records still
/// flagged `discord_pending == Some(true)` from a prior failed attempt. Returns a
/// short summary of how many items were processed. Best-effort: individual
/// failures are logged to the Webhook Log, never thrown.
#[tauri::command]
/// Re-send any Discord webhooks that failed delivery (queued on disk).
pub async fn resend_failed_webhooks(app: AppHandle) -> Result<String, String> {
    let before_pending = {
        let q = WEBHOOK_RECOVERY.get_or_init(|| Mutex::new(Vec::new()));
        q.lock().map(|g| g.len()).unwrap_or(0)
    };
    // 1) Drain the queued (outage) posts.
    drain_webhook_recovery_on_recovery(app.clone()).await;

    // 2) Re-fire any history records still flagged pending from a past failure.
    let config = crate::config::load_config(&app);
    if config.discord_webhooks.is_empty() {
        return Ok(format!(
            "Resent queue ({before_pending} item(s)); no webhooks configured."
        ));
    }
    let hist = crate::config::load_history(&app);
    let pending: Vec<UploadRecord> = hist
        .into_iter()
        .filter(|r| r.discord_pending == Some(true))
        .collect();
    let pending_count = pending.len();
    if pending_count == 0 {
        return Ok(format!(
            "Nothing pending. Drained queue ({before_pending} item(s))."
        ));
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_default();
    let mut fired = 0;
    let mut failed = 0;
    for record in pending {
        for wh in &config.discord_webhooks {
            if !wh.enabled || wh.url.trim().is_empty() {
                continue;
            }
            if !webhook_matches(&wh.filters, &record) {
                continue;
            }
            let delivered = send_discord_with_retry(
                &client,
                &wh.url,
                &record,
                build_mention_str(&wh.mention_roles, &wh.mention).as_deref(),
                wh.thread_id.as_deref(),
            )
            .await;
            log_webhook_attempt(
                &app,
                wh,
                &record,
                true,
                if delivered {
                    "delivered (manual resend)"
                } else {
                    "delivery failed (manual resend)"
                },
                Some(delivered),
            );
            if delivered {
                fired += 1;
            } else {
                failed += 1;
            }
        }
        let mut hist = crate::config::load_history(&app);
        if let Some(rec) = hist.iter_mut().find(|r| r.file_name == record.file_name) {
            rec.discord_pending = None;
            let mut map = std::collections::HashMap::new();
            map.insert(rec.file_path.clone(), rec.clone());
            let _ = crate::config::merge_history_updates(&app, &map);
        }
    }
    Ok(format!(
        "Resent: queue {before_pending} item(s) + {pending_count} pending record(s) — {fired} delivered, {failed} failed."
    ))
}

/// The dps.report host currently in use for uploads. Returns the backup domain when
/// the primary is confirmed down but the backup is reachable; otherwise the primary.
/// Both down (or fallback disabled) => primary (the pre-POST park path then holds it).
fn active_dps_endpoint(use_backup: bool) -> &'static str {
    if use_backup && dps_report_down() && !backup_dps_down() {
        "https://b.dps.report/uploadContent"
    } else {
        "https://dps.report/uploadContent"
    }
}

/// Boss HP (percent) at or below which the encounter is considered a kill.
/// ArcDPS logs failed attempts too (boss left at a sliver of HP), so a near-zero
/// scrape is NOT a kill. The parser reports HP in 0.01% integer steps, so a true
/// death is exactly 0.00% and the smallest live value is 0.01%. We require hp
/// <= 0.005 so only a 0.00% kill counts as Success (0.01%+ means boss alive).
const SUCCESS_HP_THRESHOLD: f64 = 0.005;

/// Map ids for Guild Wars 2 story instances. The EVTC/dps.report stores a story
/// map's id as the "boss id" (e.g. The Snaff Prize = 579), and dps.report returns
/// a generic `boss: "DPS.Report"` with no real name. We classify story logs off this
/// id so grouping is language/EI-version agnostic and covers every story instance —
/// not just a hardcoded name list. Seed with the known Personal Story (asura lvl-10)
/// arc; extend freely as new story instances are encountered.
const STORY_MAP_IDS: &[u16] = &[
    579, // The Snaff Prize
    584, // Taking Credit Back
    581, // A Sparkling Rescue
    594, // Stand By Your Krewe
    587, // Here, There, Everywhere
];

/// Human-readable instance name for a story map id (display + grouping bucket).
/// Falls back to the map id itself when unknown so the UI never shows a blank.
fn wvw_map_name(map_id: u16) -> String {
    match map_id {
        38 => "Eternal Battlegrounds".to_string(),
        95 => "Green Borderlands".to_string(),
        96 => "Blue Borderlands".to_string(),
        1099 => "Red Borderlands".to_string(),
        968 => "Edge of the Mists".to_string(),
        899 => "Obsidian Sanctum".to_string(),
        other => format!("WvW (map {})", other),
    }
}
fn story_map_name(map_id: u16) -> String {
    match map_id {
        579 => "The Snaff Prize".to_string(),
        584 => "Taking Credit Back".to_string(),
        581 => "A Sparkling Rescue".to_string(),
        594 => "Stand By Your Krewe".to_string(),
        587 => "Here, There, Everywhere".to_string(),
        other => format!("Story Instance {}", other),
    }
}

/// Reverse lookup: canonical story instance name -> map id. Used by the startup
/// self-heal to recognize already-named story records that lack a stored map id.
fn story_map_id_by_name(name: &str) -> Option<u16> {
    match name.trim() {
        "The Snaff Prize" => Some(579),
        "Taking Credit Back" => Some(584),
        "A Sparkling Rescue" => Some(581),
        "Stand By Your Krewe" => Some(594),
        "Here, There, Everywhere" => Some(587),
        _ => None,
    }
}

/// True if the given boss id / map id belongs to a story instance.
fn is_story_map_id(id: u16) -> bool {
    STORY_MAP_IDS.contains(&id)
}

#[cfg(target_os = "windows")]
mod win_lock_check {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    type DWORD = u32;
    type WCHAR = u16;
    type BOOL = i32;

    const CCH_RM_MAX_APP_NAME: usize = 63;
    const CCH_RM_MAX_SVC_NAME: usize = 63;

    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    struct FILETIME {
        dw_low_date_time: DWORD,
        dw_high_date_time: DWORD,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    struct RM_UNIQUE_PROCESS {
        dw_process_id: DWORD,
        process_create_time: FILETIME,
    }

    #[repr(C)]
    struct RM_PROCESS_INFO {
        process: RM_UNIQUE_PROCESS,
        str_app_name: [WCHAR; CCH_RM_MAX_APP_NAME + 1],
        str_service_short_name: [WCHAR; CCH_RM_MAX_SVC_NAME + 1],
        application_type: u32,
        app_status: u32,
        tss_session_id: DWORD,
        b_graceful_shutdown: BOOL,
    }

    #[link(name = "rstrtmgr")]
    extern "system" {
        fn RmStartSession(
            pSessionHandle: *mut DWORD,
            dwSessionFlags: DWORD,
            strSessionKey: *mut WCHAR,
        ) -> DWORD;

        fn RmEndSession(dwSessionHandle: DWORD) -> DWORD;

        fn RmRegisterResources(
            dwSessionHandle: DWORD,
            nFiles: DWORD,
            rgsFileNames: *const *const WCHAR,
            nApplications: DWORD,
            rgApplications: *const std::ffi::c_void,
            nServices: DWORD,
            rgsServiceNames: *const std::ffi::c_void,
        ) -> DWORD;

        fn RmGetList(
            dwSessionHandle: DWORD,
            pnProcInfoNeeded: *mut DWORD,
            pnProcInfo: *mut DWORD,
            rgAffectedApps: *mut RM_PROCESS_INFO,
            lpdwRebootReasons: *mut DWORD,
        ) -> DWORD;
    }

    pub fn get_locking_processes(file_path: &Path) -> Vec<String> {
        let mut processes = Vec::new();
        let os_str = file_path.as_os_str();
        let mut wide_path: Vec<u16> = os_str.encode_wide().collect();
        wide_path.push(0);

        let mut session_handle: DWORD = 0;
        let mut session_key = [0u16; 32 + 1];

        unsafe {
            let res = RmStartSession(&mut session_handle, 0, session_key.as_mut_ptr());
            if res != 0 {
                return processes;
            }

            let path_ptr = wide_path.as_ptr();
            let res = RmRegisterResources(
                session_handle,
                1,
                &path_ptr,
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
            );

            if res == 0 {
                let mut proc_info_needed: DWORD = 0;
                let mut proc_info_count: DWORD = 0;
                let mut reboot_reasons: DWORD = 0;

                let res = RmGetList(
                    session_handle,
                    &mut proc_info_needed,
                    &mut proc_info_count,
                    std::ptr::null_mut(),
                    &mut reboot_reasons,
                );

                if (res == 0 || res == 234) && proc_info_needed > 0 {
                    proc_info_count = proc_info_needed;
                    let mut affected_apps: Vec<RM_PROCESS_INFO> =
                        (0..proc_info_count).map(|_| std::mem::zeroed()).collect();

                    let res = RmGetList(
                        session_handle,
                        &mut proc_info_needed,
                        &mut proc_info_count,
                        affected_apps.as_mut_ptr(),
                        &mut reboot_reasons,
                    );

                    if res == 0 {
                        for app in affected_apps.iter().take(proc_info_count as usize) {
                            let end = app
                                .str_app_name
                                .iter()
                                .position(|&c| c == 0)
                                .unwrap_or(app.str_app_name.len());
                            if let Ok(name) = String::from_utf16(&app.str_app_name[..end]) {
                                if !name.is_empty() {
                                    processes.push(name);
                                }
                            }
                        }
                    }
                }
            }
            RmEndSession(session_handle);
        }
        processes
    }
}

#[cfg(not(target_os = "windows"))]
mod win_lock_check {
    use std::path::Path;
    pub fn get_locking_processes(_file_path: &Path) -> Vec<String> {
        Vec::new()
    }
}

// ─── Diagnostic types for troubleshooting EI crashes ─────────────────────────────

/// Detailed diagnostics for why a file might fail EI parsing
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diagnostics {
    pub file_name: String,
    pub file_size: usize,
    pub magic_bytes: String,
    pub is_zevtc: bool,
    pub header_valid: bool,
    pub revision: u8,
    pub agent_count: Option<u32>,
    pub agents_section_size: Option<usize>,
    pub first_256_bytes: String,
    pub last_256_bytes: Option<String>,
    pub file_read_success: bool,
    pub file_read_error: Option<String>,
    pub parse_players_error: Option<String>,
    pub upload_response_status: Option<u16>,
    pub upload_response_body: Option<String>,
    pub likely_cause: String,
    pub concurrent_uploaders: Vec<String>,
}

impl Diagnostics {
    fn new(file_name: String, file_path: &std::path::Path) -> Self {
        let running_uploaders = win_lock_check::get_locking_processes(file_path);

        Self {
            file_name,
            file_size: 0,
            magic_bytes: String::new(),
            is_zevtc: false,
            header_valid: false,
            revision: 0,
            agent_count: None,
            agents_section_size: None,
            first_256_bytes: String::new(),
            last_256_bytes: None,
            file_read_success: false,
            file_read_error: None,
            parse_players_error: None,
            upload_response_status: None,
            upload_response_body: None,
            likely_cause: String::new(),
            concurrent_uploaders: running_uploaders,
        }
    }

    fn hex_dump(data: &[u8], max_bytes: usize) -> String {
        let end = std::cmp::min(data.len(), max_bytes);
        data[..end]
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn determine_cause(&mut self) {
        if !self.file_read_success {
            self.likely_cause =
                "File could not be read (locked, empty, or permission denied)".to_string();
            return;
        }

        if !self.header_valid {
            self.likely_cause = format!(
                "Invalid file header (magic: {}, expected 'EVTC')",
                self.magic_bytes
            );
            return;
        }

        if self.file_size < 15360 {
            self.likely_cause = format!(
                "File is suspiciously small ({:.2} KB) — likely truncated or incomplete",
                self.file_size as f64 / 1024.0
            );
            return;
        }

        if self.agent_count.is_none() || self.agent_count == Some(0) {
            self.likely_cause = "Empty or truncated agent section in log header".to_string();
            return;
        }

        if let Some(ref err) = self.parse_players_error {
            if err.contains("truncated") {
                self.likely_cause = "File appears truncated during ArcDPS write".to_string();
            } else if err.contains("Not a valid EVTC") {
                self.likely_cause = "File format not recognized as EVTC".to_string();
            } else {
                self.likely_cause = format!("EVTC parsing error: {}", err);
            }
            return;
        }

        if let Some(status) = self.upload_response_status {
            if status == 422 {
                if let Some(ref body) = self.upload_response_body {
                    if body.contains("identical") || body.contains("already uploaded") {
                        self.likely_cause = "Duplicate upload: This file was recently uploaded and is still being processed on the server.".to_string();
                    } else {
                        self.likely_cause =
                            "dps.report rejected file - likely EI parsing failed on server"
                                .to_string();
                    }
                } else {
                    self.likely_cause =
                        "dps.report rejected file - likely EI parsing failed on server".to_string();
                }
            } else if status == 413 {
                self.likely_cause = "File too large for dps.report".to_string();
            } else if status == 400 {
                self.likely_cause = "Bad request - check file format and token".to_string();
            } else if (500..=599).contains(&status) {
                // A dps.report 5xx means the *server* is down, not the file. This is the
                // Likely Cause surfaced in the "Why on hold?" diagnostics panel.
                self.likely_cause = "server is down (dps.report is unreachable)".to_string();
            } else {
                self.likely_cause = format!("Server returned HTTP {}", status);
            }
            return;
        }

        self.likely_cause = "Unknown - check upload_response_status".to_string();
    }
}

// ─── Public types sent to the Svelte frontend ────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerInfo {
    pub display_name: String,
    pub account: String,
    pub profession: u32,
    pub elite_spec: u32,
    pub subgroup: u32,
    pub role: String, // "Tank" | "Heal" | "DPS" | "" (empty = unknown)
    #[serde(default)]
    pub dps: Option<f64>,
    #[serde(default)]
    pub cleave_dps: Option<f64>,
}

/// A user-authored note attached to a log. Stored inside `UploadRecord` so it
/// travels with the log when moved into Folders / Subfolders (those stores hold the
/// full `UploadRecord`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogNote {
    pub id: String,
    pub text: String,
    pub created_at: String, // RFC3339 timestamp
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CAArmBreakdown {
    /// Conjured Amalgamate (Normal + CM) arm breakdown. Populated by
    /// `enrich_record_from_ei` only when the EI fight is Conjured Amalgamate.
    /// HP values are percent remaining (0..100). An arm at ~0% was fully destroyed
    /// (Elite Insights reports `healthPercentBurned >= 100` for it).
    pub body_hp_left: f64,
    /// Right arm HP remaining.
    pub right_arm_hp_left: f64,
    /// Left arm HP remaining.
    pub left_arm_hp_left: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TwinLargosBreakdown {
    /// Twin Largos (Normal + CM) individual-twin HP. Populated by
    /// `enrich_record_from_ei` only when the EI fight is Twin Largos. HP values
    /// are percent remaining (0..100). A twin at ~0% was fully killed (Elite
    /// Insights reports `healthPercentBurned >= 100`). `None` for a twin the
    /// group never engaged at wipe (phase-1/2 wipe, single-twin phase).
    pub nikare_hp_left: Option<f64>,
    /// Kenut HP remaining.
    pub kenut_hp_left: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EyeBreakdown {
    /// Statue of Darkness (Eyes of the Statue) individual-eye HP. Populated by
    /// `enrich_record_from_ei` only when the EI fight is the Statue of Darkness.
    /// HP values are percent remaining (0..100). `None` for an eye the group
    /// never engaged at wipe (only one eye was damaged). An eye at ~0% was
    /// fully destroyed (Elite Insights reports `healthPercentBurned >= 100`).
    pub darkness_hp_left: Option<f64>,
    /// Eye of Despair HP remaining.
    pub despair_hp_left: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceClawBreakdown {
    /// Voice & Claw of the Fallen individual-entity HP. Populated by
    /// `enrich_record_from_ei` only when the EI fight is Voice and Claw of the
    /// Fallen. HP values are percent remaining (0..100). `None` for an entity
    /// not engaged at wipe. An entity at ~0% was fully killed (Elite Insights
    /// reports `healthPercentBurned >= 100`).
    pub voice_hp_left: Option<f64>,
    /// Claw of the Fallen HP remaining.
    pub claw_hp_left: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AetherbladeBreakdown {
    /// Aetherblade Hideout final-boss HP. Populated by `enrich_record_from_ei`
    /// only when the EI fight is Aetherblade Hideout. The fight has two phases:
    /// Captain Mai Trin (phase 1, stalls at ~10% — never reaches 0) then Echo of
    /// Scarlet (phase 2, the real final boss). `maitrin_hp_left` is present when
    /// the group wiped on Mai Trin (burned > 0, i.e. she was engaged);
    /// `scarlet_hp_left` is present when the group reached and wiped on Echo of
    /// Scarlet. Each value is percent remaining (0..100). A killed entity
    /// reports `healthPercentBurned >= 100` (~0% left) => "Killed".
    pub maitrin_hp_left: Option<f64>,
    /// Echo of Scarlet HP remaining.
    pub scarlet_hp_left: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OldLionsCourtBreakdown {
    /// Wipe phase number (1-indexed). Populated by `enrich_record_from_ei`
    /// when the EI fight is Old Lion's Court.
    pub phase: Option<u32>,
    /// True when the wipe happened during a Puzzle/CC phase.
    pub cc_wipe: bool,
    /// Old Lion's Court Watchknight HP. Populated by `enrich_record_from_ei`
    /// only when the EI fight is Old Lion's Court. HP values are percent
    /// remaining (0..100). `None` for a Watchknight the group never engaged
    /// at wipe. A killed Watchknight reports `healthPercentBurned >= 100`
    /// (~0% left) => "Killed".
    pub vermilion_hp_left: Option<f64>,
    pub indigo_hp_left: Option<f64>,
    pub arsenite_hp_left: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UploadRecord {
    pub file_name: String,
    pub file_path: String,
    pub timestamp: String,
    pub status: String,
    /// Pipeline stage for the live Active Uploads card:
    /// "Queued" -> "Reading" -> "Parsing" -> "Uploading" -> (terminal status).
    /// Lets the frontend show an honest progress pill instead of a bare spinner.
    #[serde(default)]
    pub stage: Option<String>,
    pub url: Option<String>,
    pub boss_name: Option<String>,
    pub success: Option<bool>,
    pub duration: Option<f64>,
    pub is_cm: Option<bool>,
    /// Set to `Some(true)` once the Mode flag has been confirmed against dps.report
    /// (or the local EVTC for convergences). Lets the self-heal skip records it has
    /// already verified instead of re-querying every CM-eligible Normal log forever.
    #[serde(default)]
    pub cm_verified: Option<bool>,
    pub is_lcm: Option<bool>,
    /// Quick Play raid/strike mode detected from local EVTC buff presence
    /// (`QuickplayBoost` / `QuickplayMorale`). Mirrors EI's `LogLogic.cs`.
    #[serde(default)]
    pub is_quick_play: Option<bool>,
    pub num_players: Option<u32>,
    pub players: Option<Vec<PlayerInfo>>,
    pub error_msg: Option<String>,
    pub boss_hp_left: Option<f64>,
    /// Conjured Amalgamated arm breakdown (Normal + CM). Present only for CA
    /// logs; null otherwise. `body_hp_left` is the boss body HP; the arm fields
    /// are each arm's remaining HP. Per Elite Insights, an arm at
    /// `healthPercentBurned >= 100` is fully destroyed ("Killed").
    #[serde(default)]
    pub ca_arms: Option<CAArmBreakdown>,
    /// Twin Largos (Normal + CM) individual-twin HP. Populated by
    /// `enrich_record_from_ei` only when the EI fight is Twin Largos. Each field
    /// is the twin's remaining HP (percent). `None` for a twin that was NOT
    /// engaged at wipe (e.g. phase-1/2 wipe, where only one twin was fought) —
    /// so the card shows exactly the twin(s) you actually wiped on. A twin at
    /// ~0% is "Killed" (EI reports `healthPercentBurned >= 100`).
    #[serde(default)]
    pub twin_largos: Option<TwinLargosBreakdown>,
    /// Statue of Darkness (Eyes of the Statue) individual-eye HP. Populated by
    /// `enrich_record_from_ei` when the EI fight is the Statue of Darkness. Each
    /// field is the eye's remaining HP (percent). `None` for an eye the group
    /// never engaged at wipe (only one eye was damaged). A killed eye reports
    /// `healthPercentBurned >= 100` (~0% left) => "Killed".
    #[serde(default)]
    pub eyes: Option<EyeBreakdown>,
    /// Voice & Claw of the Fallen individual-entity HP. Populated by
    /// `enrich_record_from_ei` when the EI fight is Voice and Claw of the
    /// Fallen. Each field is the entity's remaining HP (percent). `None` for an
    /// entity not engaged at wipe. A killed entity reports `healthPercentBurned
    /// >= 100` (~0% left) => "Killed".
    #[serde(default)]
    pub voice_claw: Option<VoiceClawBreakdown>,
    /// Aetherblade Hideout final-boss HP. Populated by `enrich_record_from_ei`
    /// when the EI fight is Aetherblade Hideout. The fight has two phases:
    /// Captain Mai Trin (phase 1, stalls at ~10%) then Echo of Scarlet (phase 2,
    /// the real final boss). `maitrin_hp_left` is present when the group wiped
    /// on Mai Trin (she never reaches 0% — stalled at 10%); `scarlet_hp_left` is
    /// present when the group reached and wiped on Echo of Scarlet. The card
    /// shows Mai Trin's HP if engaged (you wiped on her) else Echo's. A killed
    /// entity reports `healthPercentBurned >= 100` (~0% left) => "Killed".
    #[serde(default)]
    pub aetherblade: Option<AetherbladeBreakdown>,
    /// Old Lion's Court Watchknight HP. Populated by `enrich_record_from_ei`
    /// when the EI fight is Old Lion's Court. Each field is the Watchknight's
    /// remaining HP (percent). `None` for a Watchknight not engaged at wipe.
    /// A killed Watchknight reports `healthPercentBurned >= 100` (~0% left)
    /// => "Killed".
    #[serde(default)]
    pub old_lions_court: Option<OldLionsCourtBreakdown>,
    pub diagnostics: Option<Diagnostics>,
    pub is_convergence: Option<bool>,
    #[serde(default)]
    pub kaineng_phases: Option<Vec<crate::evtc_parser::KainengPhase>>,
    /// Ura CM/LCM health regeneration phase tracking.
    /// "AHR" = After Health Regeneration (Ura has healed past 1%, no more regen).
    /// None = not Ura, or Ura CM/LCM that hasn't reached the heal phase yet.
    #[serde(default)]
    pub ura_health_regen: Option<String>,
    #[serde(default)]
    pub is_wvw: Option<bool>,
    #[serde(default)]
    pub wvw_enemy_count: Option<usize>,
    /// dps.report `recordedAccountBy` (e.g. "Name.1234") for the uploader. Used in
    /// WvW webhook embeds ("Recorded By").
    #[serde(default)]
    pub recorded_account: Option<String>,
    /// dps.report `timeStartStd` (log recording start). Used in WvW webhook embeds ("Date").
    #[serde(default)]
    pub recorded_at: Option<String>,
    pub boss_duration: Option<f64>,
    /// Group DPS (sum of all players' all-targets DPS) fetched from dps.report's
    /// Elite Insights JSON. Used by the frontend to render a damage badge.
    /// Populated only for Kitty Golem (Special Forces Training Area) logs for now.
    #[serde(default)]
    pub group_dps: Option<f64>,
    /// True when the log is a Guild Wars 2 story instance (Personal Story, Living
    /// World, expansion story, etc.). dps.report labels these with a generic
    /// `boss: "DPS.Report"` and no real boss name, so we classify them off the
    /// map id (the EVTC stores the story map id as the "boss id"). Story logs are
    /// grouped under the "Personal Story" header with a "Story Boss" subtitle.
    #[serde(default)]
    pub is_story: Option<bool>,
    /// Map id of the instance (captured from the EVTC/dps.report), used as the
    /// stable key for story-instance classification (map ids never drift like
    /// boss-name text does across EI versions / languages).
    #[serde(default)]
    pub map_id: Option<u16>,
    #[serde(default)]
    pub notes: Vec<LogNote>,
    /// Wingman import state: None = not attempted / N/A (disabled, or skipped Convergence+CM),
    /// "failed" = auto-import at upload time failed (show retry button),
    /// "in_progress" = manual retry running, "done" = manual retry succeeded.
    #[serde(default)]
    pub wingman_status: Option<String>,
    /// Detected Wingman account for this log (primary or an alt), if any.
    #[serde(default)]
    pub wingman_account: Option<String>,
    /// Discord webhook delivery state: None = not applicable (no webhook / not sent),
    /// Some(true) = pending re-send (last attempt failed; retried on next successful
    /// upload of this log, mirroring the Wingman failed→recovery pattern),
    /// Some(false) = delivered.
    #[serde(default)]
    pub discord_pending: Option<bool>,
    /// EI parse completion tracking for parallel pipeline.
        /// Some(true) = EI parse finished, Some(false) = EI parse failed, None = not started.
        #[serde(default)]
        pub ei_done: Option<bool>,
        /// Provenance for each mode flag. Values: "ei", "evtc", "dps.report",
        /// "allowlist", or "unknown". These let the backfill avoid re-checking a
        /// flag that already has a trustworthy source.
        #[serde(default)]
        pub cm_source: Option<String>,
        #[serde(default)]
        pub lcm_source: Option<String>,
        #[serde(default)]
        pub qp_source: Option<String>,
    /// dps.report upload completion tracking for parallel pipeline.
    /// Some(true) = upload finished, Some(false) = upload failed, None = not started.
    #[serde(default)]
    pub upload_done: Option<bool>,
    /// Selected Void Lounge (VL) rank id for this log (e.g. "conqueror").
    /// None / "none" = no rank awarded. Set manually via the context-menu, or
    /// auto-awarded for a successful CM/LCM kill of an eligible encounter.
    #[serde(default, deserialize_with = "deserialize_vl_rank")]
    pub vl_rank: Option<Vec<String>>,
    /// dps.report `fightIcon` thumbnail (boss portrait). Fetched at Step 7d;
    /// serde-defaults so older history still loads.
    #[serde(default)]
    pub boss_icon: Option<String>,
    /// dps.report `fightName` (instance name, e.g. "Harvest Temple CM").
    /// Fetched at Step 7d; serde-defaults.
    #[serde(default)]
    pub instance_name: Option<String>,
    /// Per-dragon HP breakdown for multi-boss encounters (Harvest Temple Dragon
    /// Council). `None` for any other encounter — the card falls back to the
    /// single `boss_hp_left` scalar. Serde-defaults.
    #[serde(default)]
    pub bosses_hp: Option<Vec<crate::evtc_parser::DragonHp>>,
    /// Full Harvest Temple timeline (dragons + interphases) in dps.report
    /// `phases[]` order. Drives the full Dragon Council strip. `None` otherwise.
    #[serde(default)]
    pub bosses_phases: Option<Vec<crate::evtc_parser::DragonPhase>>,
    /// True when this record was populated from local EVTC parsing because
    /// dps.report enrichment failed after retries. The UI renders a degraded
    /// card and a `Local Parse` chip instead of the enriched view.
    #[serde(default)]
    pub local_fallback: bool,
    /// Dragonvoid add-species evidence from local EVTC: per-add `died` flag and
    /// last-seen `hp_left` from statechange `8`/`9`. Only populated for
    /// Dragonvoid local-fallback records; absent otherwise.
    #[serde(default)]
    pub dragonvoid_add_evidence: Option<crate::evtc_parser::DragonvoidAddEvidence>,
    #[serde(default)]
    pub cerus_empowered_stacks: Option<u32>,
    /// EI `EILogID` (authoritative encounter id from the local EI parse).
    /// Resolved via `crate::ei_ids::log_id_name`. None when EI did not run.
    #[serde(default)]
    pub ei_log_id: Option<i64>,
    /// EI `eliteInsightsVersion` reported by the local parse. Lets Settings
    /// show the actual parser version instead of a hard-coded constant.
    #[serde(default)]
    pub ei_version: Option<String>,
    /// Favorite flag — user can star logs for quick filtering.
    /// None = not favorited (default), Some(true) = favorited.
    #[serde(default)]
    pub is_favorite: Option<bool>,
}

/// Backward-compatible deserializer: old data stored `vl_rank` as a single
/// `Option<String>` (one rank id). Newer data stores `Option<Vec<String>>`
/// (a set of rank ids, so a log can earn more than one VL rank). This accepts
/// either shape and normalizes to `Option<Vec<String>>`.
pub(crate) fn deserialize_vl_rank<'de, D>(d: D) -> Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        Many(Vec<String>),
        One(String),
    }
    let raw: Option<OneOrMany> = Option::deserialize(d)?;
    Ok(match raw {
        None => None,
        Some(OneOrMany::One(s)) => {
            let s = s.trim().to_string();
            if s.is_empty() || s == "none" {
                None
            } else {
                Some(vec![s])
            }
        }
        Some(OneOrMany::Many(v)) => {
            let cleaned: Vec<String> = v
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && s != "none")
                .collect();
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned)
            }
        }
    })
}

// ─── Internal upload-response types ──────────────────────────────────────────

/// Just enough from the upload response to get id + permalink + encounter.
/// We keep `encounter` as a raw JSON Value to tolerate field additions.
#[derive(Debug, Deserialize)]
struct DpsUploadResponse {
    id: String,
    permalink: String,
    encounter: Option<Value>,
    /// Raw EVTC header info dps.report echoes back. Carries `bossId`, which for
    /// story instances is the map id (the stable key for story classification).
    #[serde(default)]
    evtc: Option<Value>,
}

// ─── History self-heal ────────────────────────────────────────────────────────
// Pre-fix uploads baked `is_cm`/`is_lcm` into history.json with the wrong values
// (e.g. dps.report names Temple of Febe "Cerus", which wasn't in the eligibility
// table, so the gate forced Normal Mode). Re-derive those flags from dps.report for
// any eligible history log still flagged false. Non-blocking, timeout-guarded, and a
// no-op once converged. Runs once at startup.
/// Robustly detect Legendary CM from a dps.report getJson payload. dps.report has
/// shipped this under several field spellings across versions — `isLegendaryCM`,
/// `isCMLegendary`, `isLegendaryCm`, and (for some fights) encoded in fightName
/// ("… LCM"). A naive `json.isLegendaryCm` lookup misses the canonical
/// `isLegendaryCM` and silently drops LCM → the badge shows plain CM (seen on Ura
/// Legendary CM). Match every known spelling + the fightName so the flag is correct.
pub fn is_legendary_cm(json: &Value) -> bool {
    let fight = json.get("fightName").and_then(|v| v.as_str()).unwrap_or("");
    let f = fight.to_lowercase();
    if f.contains("legendary") || f.contains("lcm") {
        return true;
    }
    for key in [
        "isLegendaryCM",
        "isCMLegendary",
        "isLegendaryCm",
        "isLCM",
        "lcm",
    ] {
        if let Some(true) = json.get(key).and_then(|v| v.as_bool()) {
            return true;
        }
    }
    false
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeBackfillArgs {
    /// Run the EI pass for Ura/convergence-eligible records whose local parser
    /// cannot decide LCM. Default false: startup and the safe pass stay local.
    #[serde(default)]
    pub allow_ei: bool,
    /// Maximum EI records to attempt in this run. 0/None = no EI limit when
    /// allow_ei is true; the UI uses a bounded batch so a long parse is resumable.
    #[serde(default)]
    pub limit: Option<usize>,
    /// Run even when the one-time safe pass is already marked complete. Used by
    /// the UI after a dry run that found pending changes.
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(serde::Serialize)]
pub struct ModeBackfillResult {
    pub defaults_done: bool,
    pub ei_done: bool,
    pub processed: usize,
    pub fixed: usize,
    pub ei_attempted: usize,
    pub ei_resolved: usize,
    pub ei_failed: usize,
    pub remaining_ei: usize,
    pub canceled: bool,
}

#[derive(Clone, serde::Serialize)]
struct ModeBackfillProgress {
    phase: String,
    processed: usize,
    total: usize,
    fixed: usize,
    current_boss: String,
    remaining_ei: usize,
    done: bool,
}

static MODE_BACKFILL_RUNNING: AtomicBool = AtomicBool::new(false);
static MODE_BACKFILL_CANCELLED: AtomicBool = AtomicBool::new(false);

struct ModeBackfillGuard;
impl Drop for ModeBackfillGuard {
    fn drop(&mut self) {
        MODE_BACKFILL_RUNNING.store(false, Ordering::Relaxed);
    }
}

fn mode_boss_name(rec: &UploadRecord) -> String {
    rec.boss_name
        .as_deref()
        .unwrap_or("")
        .to_lowercase()
        .replace(|c: char| !c.is_ascii_alphanumeric(), "")
}

fn mode_is_convergence(rec: &UploadRecord) -> bool {
    rec.is_convergence == Some(true)
}

fn mode_cm_eligible(rec: &UploadRecord) -> bool {
    mode_is_convergence(rec) || boss_cm_eligible(&mode_boss_name(rec))
}

fn mode_lcm_eligible(rec: &UploadRecord) -> bool {
    mode_is_convergence(rec) || boss_lcm_eligible(&mode_boss_name(rec))
}

fn mode_qp_eligible(rec: &UploadRecord) -> bool {
    quick_play_boss(&mode_boss_name(rec))
}

fn mode_local_modes(rec: &UploadRecord) -> (Option<bool>, Option<bool>, Option<bool>) {
    if rec.file_path.is_empty() {
        return (None, None, None);
    }
    let bytes = match std::fs::read(&rec.file_path) {
        Ok(b) => b,
        Err(_) => return (None, None, None),
    };
    (
        crate::evtc_parser::parse_is_cm(&bytes),
        crate::evtc_parser::parse_is_lcm(&bytes),
        crate::evtc_parser::parse_is_quick_play(&bytes),
    )
}

fn mode_ei_fields(ei: &Value, boss_clean: &str) -> (Option<bool>, Option<bool>, Option<bool>) {
    let cm = ei.get("isCM").and_then(|v| v.as_bool());
    let lcm = ei
        .get("isLegendaryCM")
        .and_then(|v| v.as_bool())
        .or_else(|| ei.get("isCMLegendary").and_then(|v| v.as_bool()))
        .or_else(|| ei.get("isLegendaryCm").and_then(|v| v.as_bool()))
        .or_else(|| if is_legendary_cm(ei) { Some(true) } else { None });
    let qp = if quick_play_boss(boss_clean) {
        let has_qp_buff = ei
            .get("presentInstanceBuffs")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter().any(|entry| {
                    entry
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(|v| v.as_u64())
                        .map(|id| crate::ei_ids::QUICK_PLAY_BUFF_IDS.contains(&(id as u32)))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
        if has_qp_buff { Some(true) } else { None }
    } else {
        None
    };
    (cm, lcm, qp)
}

/// Safe, local-only defaults. Fills only missing/wrong negatives that the
/// eligibility tables can prove; never calls EI or dps.report.
fn apply_mode_defaults(rec: &mut UploadRecord) -> bool {
    let (l_cm, l_lcm, l_qp) = mode_local_modes(rec);
    let is_conv = mode_is_convergence(rec);
    let cm_ok = mode_cm_eligible(rec);
    let lcm_ok = mode_lcm_eligible(rec);
    let qp_ok = mode_qp_eligible(rec);
    let mut changed = false;

    if is_conv {
        // Convergences are never LCM. Local CM/QP parse is the authority.
        if let Some(v) = l_cm {
            if rec.is_cm != Some(v) {
                rec.is_cm = Some(v);
                rec.cm_source = Some("evtc".into());
                changed = true;
            }
        }
        if rec.is_lcm != Some(false) {
            rec.is_lcm = Some(false);
            rec.lcm_source = Some("allowlist".into());
            changed = true;
        }
        if qp_ok {
            if let Some(v) = l_qp {
                if rec.is_quick_play != Some(v) {
                    rec.is_quick_play = Some(v);
                    rec.qp_source = Some("evtc".into());
                    changed = true;
                }
            }
        } else if rec.is_quick_play.is_none() {
            rec.is_quick_play = Some(false);
            rec.qp_source = Some("allowlist".into());
            changed = true;
        }
        return changed;
    }

    // CM: fill missing; correct a stale false only when local says CM and the
    // boss is CM-eligible. Do not downgrade a true value without EI.
    if rec.is_cm.is_none() {
        if let Some(v) = l_cm {
            rec.is_cm = Some(v);
            rec.cm_source = Some("evtc".into());
            changed = true;
        } else if !cm_ok {
            rec.is_cm = Some(false);
            rec.cm_source = Some("allowlist".into());
            changed = true;
        }
    } else if rec.is_cm == Some(false) && l_cm == Some(true) && cm_ok {
        rec.is_cm = Some(true);
        rec.cm_source = Some("evtc".into());
        changed = true;
    }

    // LCM: non-eligible bosses are never LCM. For LCM-eligible bosses, only a
    // local true is safe here; false/None is left for the EI pass.
    if !lcm_ok {
        if rec.is_lcm.is_none() || rec.is_lcm == Some(true) {
            rec.is_lcm = Some(false);
            rec.lcm_source = Some("allowlist".into());
            changed = true;
        }
    } else if rec.is_lcm.is_none() || rec.is_lcm == Some(false) {
        if l_lcm == Some(true) {
            rec.is_lcm = Some(true);
            rec.lcm_source = Some("evtc".into());
            changed = true;
        }
    }

    // QP: non-allowlisted bosses are never Quick Play. For allowlisted bosses,
    // local true wins; a local false/None waits for the EI pass.
    if !qp_ok {
        match rec.is_quick_play {
            None | Some(true) => {
                rec.is_quick_play = Some(false);
                rec.qp_source = Some("allowlist".into());
                changed = true;
            }
            _ => {}
        }
    } else if rec.is_quick_play.is_none() || rec.is_quick_play == Some(false) {
        if let Some(v) = l_qp {
            rec.is_quick_play = Some(v);
            rec.qp_source = Some("evtc".into());
            changed = true;
        }
    }

    changed
}

fn mode_needs_ei(rec: &UploadRecord) -> bool {
    if mode_is_convergence(rec) || rec.file_path.is_empty() {
        return false;
    }
    // Convergences are handled locally; Ura (and other LCM-eligible bosses)
    // need EI because the local parser cannot see their LCM statechange.
    let lcm_ok = rec.is_lcm != Some(true) && mode_lcm_eligible(rec);
    let cm_missing = rec.is_cm.is_none() && mode_cm_eligible(rec);
    lcm_ok || cm_missing
}

fn count_remaining_ei(history: &[UploadRecord]) -> usize {
    history
        .iter()
        .filter(|r| mode_needs_ei(r) && r.ei_done != Some(true))
        .count()
}

async fn run_mode_backfill(app: &AppHandle, args: &ModeBackfillArgs) -> ModeBackfillResult {
    let mut history = crate::config::load_history(app);
    let total = history.len();
    if total == 0 {
        return ModeBackfillResult {
            defaults_done: false,
            ei_done: false,
            processed: 0,
            fixed: 0,
            ei_attempted: 0,
            ei_resolved: 0,
            ei_failed: 0,
            remaining_ei: 0,
            canceled: false,
        };
    }

    let limit = args.limit.unwrap_or(usize::MAX);
    let mut updates: std::collections::HashMap<String, UploadRecord> =
        std::collections::HashMap::new();
    let mut processed = 0usize;
    let mut fixed = 0usize;
    let mut ei_attempted = 0usize;
    let mut ei_resolved = 0usize;
    let mut ei_failed = 0usize;

    let emit_progress = |processed: usize,
                        fixed: usize,
                        current_boss: String,
                        remaining_ei: usize,
                        done: bool,
                        phase: &str| {
        let _ = app.emit(
            "mode_backfill_progress",
            ModeBackfillProgress {
                phase: phase.into(),
                processed,
                total,
                fixed,
                current_boss,
                remaining_ei,
                done,
            },
        );
    };

    emit_progress(
        0,
        0,
        String::new(),
        count_remaining_ei(&history),
        false,
        "defaults",
    );

    let mut remaining_ei = count_remaining_ei(&history);

        for idx in 0..history.len() {
            let rec = &mut history[idx];

            if MODE_BACKFILL_CANCELLED.load(Ordering::Relaxed) {
                let _ = crate::config::merge_history_updates(app, &updates);
                return ModeBackfillResult {
                    defaults_done: false,
                    ei_done: false,
                    processed,
                    fixed,
                    ei_attempted,
                    ei_resolved,
                    ei_failed,
                    remaining_ei,
                    canceled: true,
                };
            }

            let mut changed = apply_mode_defaults(rec);
        let boss = mode_boss_name(rec);
        let mut ei_value: Option<Value> = None;

        if args.allow_ei {
                    if let Some(cached) = crate::ei_runner::cached_local_ei_report(app, &rec.file_path) {
                        ei_value = Some(cached);
                        rec.ei_done = Some(true);
                        ei_resolved += 1;
                    } else if mode_needs_ei(rec) && ei_attempted < limit {
                ei_attempted += 1;
                let path = rec.file_path.clone();
                let app_handle = app.clone();
                let run = tokio::task::spawn_blocking(move || {
                    crate::ei_runner::run_ei(&app_handle, std::path::Path::new(&path))
                })
                .await;
                match run {
                    Ok(Ok(ei)) => {
                        ei_value = Some(ei);
                        rec.ei_done = Some(true);
                        ei_resolved += 1;
                    }
                    Ok(Err(_)) | Err(_) => {
                        ei_failed += 1;
                    }
                }
            }
        }

        if let Some(ei) = ei_value {
            let (e_cm, e_lcm, e_qp) = mode_ei_fields(&ei, &boss);
            let (l_cm, l_lcm, l_qp) = mode_local_modes(rec);

            // CM: EI is authoritative when it has an answer; otherwise local.
            if let Some(v) = e_cm {
                if rec.is_cm != Some(v) {
                    rec.is_cm = Some(v);
                    rec.cm_source = Some("ei".into());
                    changed = true;
                }
            } else if let Some(v) = l_cm {
                if rec.is_cm != Some(v) {
                    rec.is_cm = Some(v);
                    rec.cm_source = Some("evtc".into());
                    changed = true;
                }
            }
            if e_lcm == Some(true) && rec.is_cm.is_none() {
                rec.is_cm = Some(true);
                rec.cm_source = Some("ei".into());
                changed = true;
            }

            // LCM: a local true wins; otherwise EI; otherwise non-eligible false.
            if l_lcm == Some(true) {
                if rec.is_lcm != Some(true) {
                    rec.is_lcm = Some(true);
                    rec.lcm_source = Some("evtc".into());
                    changed = true;
                }
            } else if let Some(v) = e_lcm {
                if rec.is_lcm != Some(v) {
                    rec.is_lcm = Some(v);
                    rec.lcm_source = Some("ei".into());
                    changed = true;
                }
            } else if !mode_lcm_eligible(rec) && rec.is_lcm.is_none() {
                rec.is_lcm = Some(false);
                rec.lcm_source = Some("allowlist".into());
                changed = true;
            }

            // QP: local buff scan wins; then EI buffs; then non-allowlist false.
            if let Some(v) = l_qp {
                if rec.is_quick_play != Some(v) {
                    rec.is_quick_play = Some(v);
                    rec.qp_source = Some("evtc".into());
                    changed = true;
                }
            } else if e_qp == Some(true) {
                if rec.is_quick_play != Some(true) {
                    rec.is_quick_play = Some(true);
                    rec.qp_source = Some("ei-buffs".into());
                    changed = true;
                }
            } else if !mode_qp_eligible(rec) && rec.is_quick_play.is_none() {
                rec.is_quick_play = Some(false);
                rec.qp_source = Some("allowlist".into());
                changed = true;
            }
        }

        if changed {
            updates.insert(rec.file_path.clone(), rec.clone());
            fixed += 1;
        }
        processed += 1;

                if processed % 25 == 0 {
                                    let boss_name = rec.boss_name.clone().unwrap_or_default();
                                    remaining_ei = count_remaining_ei(&history);
                                    emit_progress(
                                        processed,
                                        fixed,
                                        boss_name,
                                        remaining_ei,
                                        false,
                                        if args.allow_ei { "ei" } else { "defaults" },
                                    );
                                }
            }

            remaining_ei = count_remaining_ei(&history);
            if !args.dry_run {
                let _ = crate::config::merge_history_updates(app, &updates);

                let mut cfg = crate::config::load_config(app);
                cfg.mode_backfill_defaults_done = true;
                if args.allow_ei && remaining_ei == 0 {
                    cfg.mode_backfill_ei_done = true;
                }
                let _ = crate::config::save_config(app, &cfg);
            }

            emit_progress(
                processed,
                fixed,
                String::new(),
                remaining_ei,
                true,
                if args.allow_ei { "ei" } else { "defaults" },
            );

            ModeBackfillResult {
                defaults_done: !args.dry_run,
                ei_done: !args.dry_run && args.allow_ei && remaining_ei == 0,
                processed,
                fixed,
                ei_attempted,
                ei_resolved,
                ei_failed,
                remaining_ei,
                canceled: false,
            }
}

/// Safe mode-flag backfill. The default pass is local-only (EVTC/eligibility);
/// EI is opt-in and bounded. No dps.report network calls are made by this path.
#[tauri::command]
pub async fn backfill_mode_history(
    app: AppHandle,
    args: ModeBackfillArgs,
) -> Result<ModeBackfillResult, String> {
    if MODE_BACKFILL_RUNNING.swap(true, Ordering::Relaxed) {
        return Err("Mode backfill is already running".to_string());
    }
    let _guard = ModeBackfillGuard;
    MODE_BACKFILL_CANCELLED.store(false, Ordering::Relaxed);

    // The safe pass is a one-time migration; don't repeat it on every launch.
    // Dry runs and explicit forced applies are allowed after completion.
    if !args.allow_ei && !args.dry_run && !args.force
        && crate::config::load_config(&app).mode_backfill_defaults_done
    {
        return Ok(ModeBackfillResult {
            defaults_done: true,
            ei_done: crate::config::load_config(&app).mode_backfill_ei_done,
            processed: 0,
            fixed: 0,
            ei_attempted: 0,
            ei_resolved: 0,
            ei_failed: 0,
            remaining_ei: count_remaining_ei(&crate::config::load_history(&app)),
            canceled: false,
        });
    }

    let result = run_mode_backfill(&app, &args).await;
    let _ = app.emit(
        "mode_backfill_progress",
        ModeBackfillProgress {
            phase: "done".into(),
            processed: result.processed,
            total: result.processed,
            fixed: result.fixed,
            current_boss: String::new(),
            remaining_ei: result.remaining_ei,
            done: true,
        },
    );
    Ok(result)
}

#[tauri::command]
pub fn cancel_mode_backfill() {
    MODE_BACKFILL_CANCELLED.store(true, Ordering::Relaxed);
}

#[derive(serde::Serialize)]
pub struct ModeBackfillRuntimeState {
    pub running: bool,
    pub canceled: bool,
}

#[tauri::command]
pub fn get_mode_backfill_runtime() -> ModeBackfillRuntimeState {
    ModeBackfillRuntimeState {
        running: MODE_BACKFILL_RUNNING.load(Ordering::Relaxed),
        canceled: MODE_BACKFILL_CANCELLED.load(Ordering::Relaxed),
    }
}

/// Clear a stuck run flag without touching history. Only the UI's explicit
/// "reset stuck state" action calls this; a normal command completion clears
/// the guard through its Drop impl.
#[tauri::command]
pub fn reset_mode_backfill_guard() {
    MODE_BACKFILL_RUNNING.store(false, Ordering::Relaxed);
    MODE_BACKFILL_CANCELLED.store(true, Ordering::Relaxed);
}

#[tauri::command]
pub fn get_mode_backfill_status(app: AppHandle) -> ModeBackfillResult {
    let cfg = crate::config::load_config(&app);
    let history = crate::config::load_history(&app);
    ModeBackfillResult {
        defaults_done: cfg.mode_backfill_defaults_done,
        ei_done: cfg.mode_backfill_ei_done,
        processed: 0,
        fixed: 0,
        ei_attempted: 0,
        ei_resolved: 0,
        ei_failed: 0,
        remaining_ei: count_remaining_ei(&history),
        canceled: false,
    }
}

/// Re-derive is_cm/is_lcm for all history records where the flag is missing but the log can be re-parsed.
#[allow(dead_code)]
fn cached_cm_repair_applies(rec: &UploadRecord, ei: &Value) -> bool {
    rec.is_cm == Some(false)
        && !rec.file_path.is_empty()
        && boss_cm_eligible(&mode_boss_name(rec))
        && mode_ei_fields(ei, &mode_boss_name(rec)).0 == Some(true)
}

async fn repair_cm_from_cached_ei(app: &AppHandle) -> usize {
    // Repair false CM flags for CM-eligible logs whose cached Elite Insights
    // report says CM. This is local-only (no dps.report/EI run) and fixes
    // records written before the enrichment fix or by an older build.
    let history = crate::config::load_history(app);
    let mut updates: std::collections::HashMap<String, UploadRecord> =
        std::collections::HashMap::new();
    let mut fixed = 0;

    for mut rec in history {
        if rec.is_cm != Some(false)
            || !boss_cm_eligible(&mode_boss_name(&rec))
            || rec.file_path.is_empty()
        {
            continue;
        }
        let Some(ei) =
            crate::ei_runner::cached_local_ei_report(app, &rec.file_path)
        else {
            continue;
        };
        if cached_cm_repair_applies(&rec, &ei) {
            rec.is_cm = Some(true);
            rec.cm_source = Some("ei".into());
            rec.cm_verified = Some(true);
            updates.insert(rec.file_path.clone(), rec.clone());
            fixed += 1;
        }
    }

    if !updates.is_empty() {
        if let Err(e) = crate::config::merge_history_updates(app, &updates) {
            eprintln!("[cm-cached-repair] failed to save updates: {e}");
        }
    }
    fixed
}

/// A false Fractal CM flag needs a trusted mode source before the startup repair
/// skips it. `ei`/`dps.report` are the sources written by this repair; rows
/// without one are re-checked and stamped.
fn fractal_cm_repair_pending(rec: &UploadRecord) -> bool {
    rec.is_cm == Some(false)
        && rec.url.is_some()
        && is_fractal_boss(&mode_boss_name(rec))
        && !matches!(rec.cm_source.as_deref(), Some("ei") | Some("dps.report"))
}

/// The CM value stored in an EI report (top-level fight mode). Returns `None`
/// when the report does not cover this mode, so the caller can fall back.
fn fractal_cm_mode(rec: &UploadRecord, ei: &Value) -> Option<bool> {
    mode_ei_fields(ei, &mode_boss_name(rec)).0
}

/// Apply a verified CM value, stamping the source and verified flag even when
/// the value is false. A false value is a valid Normal result, not an error.
fn apply_fractal_cm_mode(rec: &mut UploadRecord, cm: bool, source: &str) -> bool {
    if cm {
        rec.is_cm = Some(true);
        rec.cm_source = Some(source.into());
        rec.cm_verified = Some(true);
        true
    } else {
        rec.cm_source = Some(source.into());
        rec.cm_verified = Some(true);
        false
    }
}

async fn fetch_dps_report_json(client: &reqwest::Client, url: &str) -> Option<Value> {
    let api_url = format!("https://dps.report/getJson?permalink={}", dps_permalink(url));
    let resp = client.get(&api_url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

/// Repair false Fractal CM flags that have no trusted mode source.
///
/// Cached or freshly run local EI is authoritative and offline. dps.report is
/// used only when the local log is missing or EI has no mode for the boss, so
/// the sweep does not make broad network calls. Processing is capped per launch;
/// stamped records are skipped next time, so any remainder resumes automatically.
async fn repair_fractal_cm_from_local_or_dps(app: &AppHandle) -> usize {
    const MAX_PER_RUN: usize = 50;

    let history = crate::config::load_history(app);
    let total = history
        .iter()
        .filter(|rec| fractal_cm_repair_pending(rec))
        .count();
    if total == 0 {
        return 0;
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap_or_default();
    let mut updates: std::collections::HashMap<String, UploadRecord> =
        std::collections::HashMap::new();
    let mut cm_fixed = 0;
    let mut normal_verified = 0;
    let mut processed = 0;

    for mut rec in history {
        if !fractal_cm_repair_pending(&rec) {
            continue;
        }
        if processed >= MAX_PER_RUN {
            break;
        }
        processed += 1;

        let mut mode: Option<bool> = None;
        let mut source: Option<&str> = None;

        let cached = if rec.file_path.is_empty() {
            None
        } else {
            crate::ei_runner::cached_local_ei_report(app, &rec.file_path)
        };
        if let Some(ei) = cached {
            mode = fractal_cm_mode(&rec, &ei);
            source = Some("ei");
        } else if !rec.file_path.is_empty()
            && std::path::Path::new(&rec.file_path).exists()
        {
            let path = rec.file_path.clone();
                        let path_for_ei = path.clone();
                                    let app_handle = app.clone();
                                    match tokio::task::spawn_blocking(move || {
                                        crate::ei_runner::run_ei(&app_handle, std::path::Path::new(&path_for_ei))
                                    })
                        .await
                        {
                            Ok(Ok(ei)) => {
                                crate::ei_runner::store_local_ei_report(app, &path, ei.clone());
                                mode = fractal_cm_mode(&rec, &ei);
                                source = Some("ei");
                            }
                            Ok(Err(e)) => eprintln!(
                                "[cm-fractal-repair] local EI failed for {}: {e}",
                                rec.file_path
                            ),
                            Err(e) => eprintln!(
                                "[cm-fractal-repair] local EI task failed for {}: {e}",
                                rec.file_path
                            ),
                        }
                    }

        if mode.is_none() {
            if let Some(url) = rec.url.as_ref() {
                if let Some(json) = fetch_dps_report_json(&client, url).await {
                    mode = fractal_cm_mode(&rec, &json);
                    source = Some("dps.report");
                }
            }
        }

        let Some(cm) = mode else {
            eprintln!(
                "[cm-fractal-repair] left unverified: {} ({})",
                rec.boss_name.clone().unwrap_or_default(),
                rec.file_path
            );
            continue;
        };

        if apply_fractal_cm_mode(&mut rec, cm, source.unwrap_or("dps.report")) {
            cm_fixed += 1;
        } else {
            normal_verified += 1;
        }
        updates.insert(rec.file_path.clone(), rec.clone());
        if let Err(e) = crate::config::merge_history_updates(app, &updates) {
            eprintln!("[cm-fractal-repair] failed to save updates: {e}");
        }
        updates.clear();

        let _ = app.emit(
            "repair_progress",
            RepairProgress {
                processed,
                total,
                fixed: cm_fixed + normal_verified,
                current_boss: rec.boss_name.clone().unwrap_or_default(),
                done: false,
            },
        );
    }

    if processed >= total {
        let _ = app.emit(
            "repair_progress",
            RepairProgress {
                processed,
                total,
                fixed: cm_fixed + normal_verified,
                current_boss: String::new(),
                done: true,
            },
        );
    }
    if processed > 0 {
        eprintln!(
            "[cm-fractal-repair] checked {processed}/{total}; CM fixed {cm_fixed}, Normal verified {normal_verified}"
        );
    }
    cm_fixed
}

pub async fn repair_history_cm_flags(app: AppHandle) {
    // Repair false CM flags from the local EI cache first, then re-check false
    // Fractals with cached/local EI (dps.report only when the local log is
    // unavailable), and finally run the safe local-only default backfill.
    let cached_fixed = repair_cm_from_cached_ei(&app).await;
    if cached_fixed > 0 {
        eprintln!("[cm-cached-repair] fixed {cached_fixed} record(s) from cached EI");
    }
    let fractal_fixed = repair_fractal_cm_from_local_or_dps(&app).await;
    if fractal_fixed > 0 {
        eprintln!("[cm-fractal-repair] fixed {fractal_fixed} Fractal CM record(s)");
    }
    let args = ModeBackfillArgs {
        allow_ei: false,
        limit: None,
        force: false,
        dry_run: false,
    };
    let _ = backfill_mode_history(app, args).await;
}

/// Old network implementation kept only as a reference; not called.
#[allow(dead_code)]
async fn repair_history_cm_flags_legacy_network(app: AppHandle) {
    use std::time::Duration as StdDuration;
    let snapshot = crate::config::load_history(&app);
    if snapshot.is_empty() {
        return;
    }
    let client = reqwest::Client::builder()
        .timeout(StdDuration::from_secs(10))
        .build()
        .unwrap_or_default();

    // Compute the full repaired record per file_path on a snapshot copy. The
    // network-bound sweep stays OFF the history lock; we merge results under the
    // lock at the end so a concurrent upload isn't clobbered.
    let mut updates: std::collections::HashMap<String, crate::uploader::UploadRecord> =
        std::collections::HashMap::new();
    let mut working = snapshot.clone();
    let vloxx_repair_pending = !crate::config::load_config(&app).vloxx_lcm_repair_done;
    let mut vloxx_fixed: usize = 0;
    // Count how many records will actually be re-queried so the UI can show a total.
    // A record needs work when it is either CM/LCM/success-bad AND has a permalink to
    // re-check. The previous filter counted the *opposite* (records to skip), which
    // made `repair_total` ~entire history and the banner fire on every launch even
    // with zero real work.
    let repair_total = working
        .iter()
        .filter(|rec| {
            let boss = rec
                .boss_name
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .replace(|c: char| !c.is_ascii_alphanumeric(), "");
            let is_conv = rec.is_convergence == Some(true);
            let cm_bad = rec.cm_verified != Some(true)
                && (rec.is_cm.is_none() || (rec.is_cm == Some(false) && boss_cm_eligible(&boss)));
            let lcm_eligible = is_conv || boss_lcm_eligible(&boss);
            // Also re-check records stored as Some(false) — local EVTC parse
            // can't detect Ura LCM (arcdps doesn't emit statechange 36 for it),
            // so early uploads landed at is_lcm=Some(false) and stayed wrong.
            let lcm_bad = lcm_eligible && (rec.is_lcm.is_none() || rec.is_lcm == Some(false));
            let success_bad = rec.url.is_some()
                && rec.success == Some(false)
                && rec
                    .boss_hp_left
                    .map(|hp| hp <= SUCCESS_HP_THRESHOLD)
                    .unwrap_or(false);
            let quickplay_bad = rec.is_quick_play.is_none() && rec.url.is_some();
            (cm_bad || lcm_bad || success_bad || quickplay_bad) && rec.url.is_some()
        })
        .count();
    if repair_total > 0 {
        let _ = app.emit(
            "repair_progress",
            RepairProgress {
                processed: 0,
                total: repair_total,
                fixed: 0,
                current_boss: String::new(),
                done: false,
            },
        );
    }
    let mut fixed_count: usize = 0;
    for rec in working.iter_mut() {
        let boss = rec
            .boss_name
            .as_deref()
            .unwrap_or("")
            .to_lowercase()
            .replace(|c: char| !c.is_ascii_alphanumeric(), "");
        let is_conv = rec.is_convergence == Some(true);
        let lcm_eligible = is_conv || boss_lcm_eligible(&boss);

        // Targeted repair for Vloxx LCM logs that were stored as plain CM before
        // LCM support landed. Local EVTC parse (85M HP threshold) is authoritative.
        if vloxx_repair_pending
            && lcm_eligible
            && rec.is_lcm != Some(true)
            && !rec.file_path.is_empty()
            && (boss == "vloxx" || boss == "nexusofeternity")
        {
            if let Ok(bytes) = std::fs::read(&rec.file_path) {
                if crate::evtc_parser::parse_is_lcm(&bytes) == Some(true) {
                    rec.is_lcm = Some(true);
                    updates.insert(rec.file_path.clone(), rec.clone());
                    vloxx_fixed += 1;
                    let _ = crate::config::merge_history_updates(&app, &updates);
                    updates.clear();
                }
            }
        }

        // ── Convergences: dps.report does NOT run Elite Insights on them, so its
        //    `isCM` / `success` fields are blank. The local EVTC parse is the only
        //    trustworthy source. Old logs stored before the convergence fix landed
        //    with `is_cm = None` (or a wrong `Some(false)`) and a stale
        //    `boss_hp_left` — re-derive both here from the on-disk .zevtc. ──────────
        if is_conv {
            // Read the original log bytes if they still exist on disk.
            let local_cm: Option<Option<bool>> = if !rec.file_path.is_empty() {
                std::fs::read(&rec.file_path)
                    .ok()
                    .map(|bytes| crate::evtc_parser::parse_is_cm(&bytes))
            } else {
                None
            };
            let local_lcm: Option<Option<bool>> = if !rec.file_path.is_empty() {
                std::fs::read(&rec.file_path)
                    .ok()
                    .map(|bytes| crate::evtc_parser::parse_is_lcm(&bytes))
            } else {
                None
            };
            let local_quick_play: Option<Option<bool>> = if !rec.file_path.is_empty() {
                std::fs::read(&rec.file_path)
                    .ok()
                    .map(|bytes| crate::evtc_parser::parse_is_quick_play(&bytes))
            } else {
                None
            };

            // CM: correct when the local parse is confident (Some), even when
            // the stored value is stale or wrong.
            if let Some(Some(cm)) = local_cm {
                if rec.is_cm != Some(cm) {
                    rec.is_cm = Some(cm);
                    rec.cm_verified = Some(true);
                    updates.insert(rec.file_path.clone(), rec.clone());
                }
            }
            // LCM: convergences are never LCM; only write when missing.
            if rec.is_lcm.is_none() {
                if let Some(Some(lcm)) = local_lcm {
                    rec.is_lcm = Some(lcm);
                    updates.insert(rec.file_path.clone(), rec.clone());
                }
            }
            // Clear a stale HP-left figure on a successful convergence so the UI
            // stops rendering "0.00% HP Left" next to a green Success.
            if rec.success == Some(true) && rec.boss_hp_left.is_some() {
                rec.boss_hp_left = None;
                updates.insert(rec.file_path.clone(), rec.clone());
            }
            // Quick Play: only trust local buff-scan for convergences whose boss
            // actually supports Quick Play. Outside the allowlist, the buff scan
            // is unreliable, so we leave `is_quick_play` alone.
            let boss_for_qp = rec
                .boss_name
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .replace(|c: char| !c.is_ascii_alphanumeric(), "");
            if quick_play_boss(&boss_for_qp) {
                if let Some(Some(qp)) = local_quick_play {
                    if rec.is_quick_play != Some(qp) {
                        rec.is_quick_play = Some(qp);
                        updates.insert(rec.file_path.clone(), rec.clone());
                    }
                }
            }
            // Convergences don't use the dps.report EI network path below.
            continue;
        }

        // ── Non-convergence logs: use the dps.report EI JSON (existing path) ──────
        // Re-query dps.report for the authoritative `isCM` when:
        //  - it is missing (None), OR
        //  - a CM-eligible boss was stored as Some(false). Pre-fix logs baked the
        //    wrong Normal flag because their local EVTC is encrypted (arcdps default)
        //    and unparsable by parse_is_cm; dps.report is the only source that knows
        //    the real CM value. Genuinely-Normal logs stay Normal (dps.report also
        //    returns false, so no change is written).
        // Only re-query when the Mode flag hasn't been confirmed yet. Without this
        // guard, every genuinely-Normal CM-eligible log matches forever (dps.report
        // returns false, we write Some(false), it still matches next launch → the
        // self-heal re-fires on every app start). `cm_verified` is set to Some(true)
        // once dps.report has been consulted for this record.
        let cm_bad = rec.cm_verified != Some(true)
            && (rec.is_cm.is_none() || (rec.is_cm == Some(false) && boss_cm_eligible(&boss)));
        // Local EVTC fallback for old records: dps.report's isCM can be wrong for
        // newer bosses (e.g. Vloxx CM) that don't emit statechange 35 on dps.report's
        // end. When the boss is CM-eligible and dps.report said Some(false), try the
        // local parse (HP threshold) — if it says CM, override the stale value.
        let cm_local_override =
            rec.cm_verified == Some(true) && rec.is_cm == Some(false) && boss_cm_eligible(&boss);
        // Also re-check records stored as Some(false) — local EVTC parse
        // can't detect Ura LCM (arcdps doesn't emit statechange 36 for it),
        // so early uploads landed at is_lcm=Some(false) and stayed wrong.
        let lcm_bad = lcm_eligible && (rec.is_lcm.is_none() || rec.is_lcm == Some(false));
        // Also re-derive `success` from dps.report (Option B): a completed log whose
        // local HP scrape is ~0% is a kill even if EI mislabeled it. Only skip when there
        // is genuinely nothing to repair and we have no permalink to re-check.
        let success_bad = rec.url.is_some()
            && rec.success == Some(false)
            && rec
                .boss_hp_left
                .map(|hp| hp <= SUCCESS_HP_THRESHOLD)
                .unwrap_or(false);
        let quickplay_bad = rec.is_quick_play.is_none() && rec.url.is_some();
        if (!cm_bad && !cm_local_override && !lcm_bad && !success_bad && !quickplay_bad)
            || rec.url.is_none()
        {
            continue;
        }
        let permalink = dps_permalink(&rec.url.clone().unwrap());
        let url = format!("https://dps.report/getJson?permalink={}", permalink);
        let ok = match client.get(&url).send().await {
            Ok(r) => r.json::<Value>().await.ok(),
            Err(_) => None,
        };
        if let Some(json) = ok {
            if cm_bad {
                let api_cm = json.get("isCM").and_then(|v| v.as_bool());
                if let Some(v) = api_cm {
                    rec.is_cm = Some(v);
                    // Mark as confirmed so the self-heal never re-queries this
                    // record (a Normal log returns false and would otherwise loop).
                    rec.cm_verified = Some(true);
                }
            }
            // Local EVTC fallback: dps.report's isCM can be stale/wrong for newer
            // bosses (e.g. Vloxx CM). When the local parse (health-threshold)
            // says CM=true, override dps.report's Some(false).
            if cm_local_override {
                let local_cm = if !rec.file_path.is_empty() {
                    std::fs::read(&rec.file_path)
                        .ok()
                        .map(|bytes| crate::evtc_parser::parse_is_cm(&bytes))
                } else {
                    None
                };
                if local_cm == Some(Some(true)) {
                    rec.is_cm = Some(true);
                }
            }
            if lcm_bad {
                // For Ura, EI doesn't expose isLegendaryCM in JSON.
                // Trust local EVTC parse (HP threshold) over is_legendary_cm helper.
                let from_dps = is_legendary_cm(&json);
                let from_local = rec.is_lcm == Some(true);
                // Also check local EVTC parse for LCM (HP threshold detection)
                let local_lcm: Option<Option<bool>> = if !rec.file_path.is_empty() {
                    std::fs::read(&rec.file_path)
                        .ok()
                        .map(|bytes| crate::evtc_parser::parse_is_lcm(&bytes))
                } else {
                    None
                };
                let local_says_lcm = local_lcm == Some(Some(true));
                if from_dps || from_local || local_says_lcm {
                    rec.is_lcm = Some(true);
                }
            }
            // Re-derive the kill/wipe verdict (Option B). Prefer dps.report's EI
            // success, but a completed log whose local HP scrape is ~0% is a kill
            // regardless of what EI said — this corrects the enrage-at-0% EI quirk
            // and flips mislabeled wipes (e.g. Decima CM kill) to Success.
            if success_bad {
                let api_success = json.get("success").and_then(|v| v.as_bool());
                let local_kill = rec
                    .boss_hp_left
                    .map(|hp| hp <= SUCCESS_HP_THRESHOLD)
                    .unwrap_or(false);
                if api_success == Some(true) || local_kill {
                    rec.success = Some(true);
                    rec.boss_hp_left = None;
                }
            }
            if quickplay_bad {
                if let Some(buffs) = json.get("presentInstanceBuffs").and_then(|v| v.as_array()) {
                    for entry in buffs {
                        if let Some(arr) = entry.as_array() {
                            if let Some(id) = arr.first().and_then(|v| v.as_u64()) {
                                if crate::ei_ids::QUICK_PLAY_BUFF_IDS.contains(&(id as u32)) {
                                    rec.is_quick_play = Some(true);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            updates.insert(rec.file_path.clone(), rec.clone());
            // Persist each corrected record immediately (not just at the end). If the
            // app is closed mid-sweep, already-stamped records stay stamped on disk,
            // so the next launch re-finds far less work instead of the same 131 forever.
            let _ = crate::config::merge_history_updates(&app, &updates);
            updates.clear();
            // Emit live progress so the UI can show "Repairing Mode badges: N / total".
            fixed_count += 1;
            let _ = app.emit(
                "repair_progress",
                RepairProgress {
                    processed: fixed_count,
                    total: repair_total,
                    fixed: fixed_count,
                    current_boss: rec.boss_name.clone().unwrap_or_default(),
                    done: false,
                },
            );
        }
    }
    if repair_total > 0 {
        let _ = app.emit(
            "repair_progress",
            RepairProgress {
                processed: repair_total,
                total: repair_total,
                fixed: fixed_count,
                current_boss: String::new(),
                done: true,
            },
        );
    }
    if vloxx_repair_pending {
        let mut cfg = crate::config::load_config(&app);
        cfg.vloxx_lcm_repair_done = true;
        let _ = crate::config::save_config(&app, &cfg);
        if vloxx_fixed > 0 {
            let _ = app.emit("vloxx_lcm_repaired", vloxx_fixed);
        }
    }
}

/// One-time self-heal: re-parse Cerus logs in history that either have no empowered stacks
/// parsed yet (None) or got mapped to 0 due to the startup transient 0% HP bug.
#[allow(dead_code)]
/// Re-derive Cerus empowered-stack counts for history records that are missing them.
pub async fn repair_history_cerus_empowered_stacks(app: AppHandle) {
    let snapshot = crate::config::load_history(&app);
    if snapshot.is_empty() {
        return;
    }

    let mut updates: std::collections::HashMap<String, crate::uploader::UploadRecord> =
        std::collections::HashMap::new();

    for mut rec in snapshot {
        let boss_lower = rec.boss_name.as_deref().unwrap_or("").to_lowercase();
        let is_cerus = boss_lower.contains("cerus") || boss_lower.contains("febe");
        if !is_cerus {
            continue;
        }

        // Re-parse the local .zevtc/.evtc with the corrected parser. Pulls that
        // never reach <=50% HP now return None, correcting a stale end-of-log
        // stack count from a >50% pull to None here.
        let path = std::path::Path::new(&rec.file_path);
        if !path.exists() {
            continue;
        }
        let Some(file_bytes) = std::fs::read(path).ok() else {
            continue;
        };
        let stacks = crate::evtc_parser::parse_cerus_empowered_stacks(&file_bytes);

        // Persist the corrected stack count (overwrites the old wrong value).
        if rec.cerus_empowered_stacks != stacks {
            rec.cerus_empowered_stacks = stacks;
            updates.insert(rec.file_path.clone(), rec.clone());
        }

        // Re-derive the Petrified rank from scratch: strip it, then re-add only if the
        // corrected parser + auto rule genuinely grant it. This removes any Petrified
        // wrongly awarded on a >50% pull, and restores it for legitimate <=50% reaches.
        let boss_key = rec
            .boss_name
            .as_deref()
            .unwrap_or("")
            .to_lowercase()
            .replace(|c: char| !c.is_ascii_alphanumeric(), "");
        let should_have = crate::vl_ranks::auto_petrified_for(
            &boss_key,
            rec.is_cm,
            rec.is_lcm,
            rec.is_convergence == Some(true),
            stacks,
        );
        let had_petrified = rec
            .vl_rank
            .as_ref()
            .map_or(false, |v| v.iter().any(|r| r == "petrified"));
        if had_petrified != should_have {
            let set = rec.vl_rank.get_or_insert_with(Vec::new);
            if should_have && !set.iter().any(|r| r == "petrified") {
                set.push("petrified".to_string());
                updates.insert(rec.file_path.clone(), rec.clone());
            } else if !should_have {
                set.retain(|r| r != "petrified");
                updates.insert(rec.file_path.clone(), rec.clone());
            }
        }
    }

    if !updates.is_empty() {
        let _ = crate::config::merge_history_updates(&app, &updates);
    }
}

/// One-time self-heal: re-parse local EVTC logs for is_cm / is_lcm flags to correct

/// One-time self-heal: fetch group DPS for existing Kitty Golem history logs that
/// predate the DMG badge (they have no `group_dps`). Golem-only, per user scope.
/// Repairs BOTH known config profiles so the badge shows regardless of which build
/// the user launched. Non-blocking, timeout-guarded, no-op once converged.
pub async fn repair_history_group_dps(app: AppHandle) {
    use std::time::Duration as StdDuration;
    let client = reqwest::Client::builder()
        .timeout(StdDuration::from_secs(15))
        .build()
        .unwrap_or_default();

    // Both legacy + current config dirs (app id changed from gw2-log-uploader -> portal-protocol).
    let base = app.path().app_config_dir().ok();
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(b) = base {
        dirs.push(b.clone());
        // sibling legacy dir
        if let Some(parent) = b.parent() {
            dirs.push(parent.join("com.usuario.gw2-log-uploader"));
        }
    }
    for dir in dirs {
        let hist_path = dir.join("history.json");
        if !hist_path.exists() {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&hist_path) else {
            continue;
        };
        let Ok(mut history) = serde_json::from_str::<Vec<UploadRecord>>(&content) else {
            continue;
        };
        if history.is_empty() {
            continue;
        }
        let mut changed = false;
        for rec in history.iter_mut() {
            if rec.group_dps.is_some() || !is_kitty_golem(&rec.boss_name) || rec.url.is_none() {
                continue;
            }
            let permalink = dps_permalink(&rec.url.clone().unwrap());
            let url = format!("https://dps.report/getJson?permalink={}", permalink);
            if let Ok(resp) = client.get(&url).send().await {
                if let Ok(json) = resp.json::<Value>().await {
                    if let Some(dps) =
                        json.get("players")
                            .and_then(|v| v.as_array())
                            .and_then(|players| {
                                let mut total = 0.0_f64;
                                let mut any = false;
                                for p in players {
                                    if let Some(dps_all) =
                                        p.get("dpsAll").and_then(|v| v.as_array())
                                    {
                                        if let Some(first) = dps_all.first() {
                                            if let Some(d) =
                                                first.get("dps").and_then(|v| v.as_f64())
                                            {
                                                total += d;
                                                any = true;
                                            }
                                        }
                                    }
                                }
                                if any {
                                    Some(total)
                                } else {
                                    None
                                }
                            })
                    {
                        rec.group_dps = Some(dps);
                        changed = true;
                    }
                } // Ok(resp)
            }
        }
        if changed {
            let json = serde_json::to_string(&history).unwrap_or_default();
            let _ = crate::config::write_atomic(&hist_path, json.as_bytes());
        }
    }
}

/// One-time self-heal: re-derive auto-awarded VL ranks for history entries
/// that carry a plain CM rank where the stricter Legendary CM rank applies.
/// Corrects only auto-awarded ranks — any rank the user set manually is left
/// alone.
pub async fn repair_history_vl_ranks(app: AppHandle) {
    let snapshot = crate::config::load_history(&app);
    if snapshot.is_empty() {
        return;
    }
    let mut updates: std::collections::HashMap<String, crate::uploader::UploadRecord> =
        std::collections::HashMap::new();
    let mut working = snapshot;
    for rec in working.iter_mut() {
        let Some(set) = rec.vl_rank.clone() else {
            continue;
        };
        let boss = rec
            .boss_name
            .as_deref()
            .unwrap_or("")
            .to_lowercase()
            .replace(|c: char| !c.is_ascii_alphanumeric(), "");
        // Re-derive the auto rank for this encounter (None if no longer eligible).
        let correct_auto = crate::vl_ranks::auto_rank_for(
            &boss,
            rec.is_cm,
            rec.is_lcm,
            rec.is_convergence == Some(true),
            rec.success,
        );
        // A manual rank (petrified/insatiable/empowered) was intentionally chosen by
        // the user and is left alone. Only the auto ranks (conqueror/legendary) are
        // repaired — and only when present in the set.
        let mut new_set: Vec<String> = set
            .into_iter()
            .filter(|r| {
                let is_auto_rank = matches!(r.as_str(), "conqueror" | "legendary");
                if !is_auto_rank {
                    return true; // keep manual ranks
                }
                // keep auto rank only if it still matches the correct auto rank
                correct_auto.as_deref() == Some(r.as_str())
            })
            .collect();
        // If an auto rank was expected but missing (pre-fix it was never set), add it.
        if let Some(auto_id) = correct_auto {
            if !new_set.iter().any(|r| r == &auto_id) {
                new_set.push(auto_id);
            }
        }
        rec.vl_rank = if new_set.is_empty() {
            None
        } else {
            Some(new_set)
        };
        updates.insert(rec.file_path.clone(), rec.clone());
    }
    let _ = crate::config::merge_history_updates(&app, &updates);
}

// ─── Story-instance re-classification (self-heal) ─────────────────────────────
// Pre-fix builds stored story instances under the fallback name "Encounter <mapid>"
// (because dps.report returns a generic boss for story logs) and left them outside the
// Personal Story bucket. Re-derive the real instance name + is_story flag from the map
// id embedded in that fallback string. If the record already has a processed dps.report
// permalink, also enrich success/duration from it (timeout-guarded, best-effort).
/// Re-derive story-instance classification for history records.
pub async fn repair_history_story_classification(app: AppHandle) {
    use std::time::Duration as StdDuration;
    let snapshot = crate::config::load_history(&app);
    if snapshot.is_empty() {
        return;
    }
    let client = reqwest::Client::builder()
        .timeout(StdDuration::from_secs(10))
        .build()
        .unwrap_or_default();

    let mut updates: std::collections::HashMap<String, crate::uploader::UploadRecord> =
        std::collections::HashMap::new();
    let mut working = snapshot;
    for rec in working.iter_mut() {
        let boss = rec.boss_name.as_deref().unwrap_or("").to_string();
        // Resolve the story map id from either an explicit map_id on the record, the
        // "Encounter <mapid>" fallback the local parser emits, OR a known story name.
        let mut mapid: Option<u16> = rec.map_id;
        if mapid.is_none() {
            let b = boss.trim();
            if let Some(rest) = b.strip_prefix("Encounter ") {
                mapid = rest.trim().parse::<u16>().ok();
            }
        }
        if mapid.is_none() {
            // Already-named story records (uploaded before the map_id field existed) carry
            // the real instance name with no map id — match them by canonical name.
            mapid = story_map_id_by_name(&boss);
        }
        let Some(mid) = mapid else { continue };
        if !is_story_map_id(mid) {
            continue; // not a known story instance — leave untouched
        }
        // Reclassify locally (no network needed for naming/grouping).
        rec.is_story = Some(true);
        rec.map_id = Some(mid);
        // Story steps are linear (no win/lose) — dps.report leaves `success` null.
        // Treat a Completed story log as a finished step (success = true) so the UI
        // shows a neutral "Completed" badge instead of "? Unknown".
        if rec.success.is_none() && rec.status == "Completed" {
            rec.success = Some(true);
        }
        let canonical = story_map_name(mid);
        if rec.boss_name.as_deref() != Some(canonical.as_str()) {
            rec.boss_name = Some(canonical);
        }
        // If we have a processed permalink, enrich from it. dps.report has already
        // run Elite Insights for the 422 case, so we can resolve the verdict + duration
        // and flip a stale "Processing" record to "Completed" (it's no longer processing).
        if let Some(permalink) = rec.url.clone() {
            if rec.success.is_none()
                || rec.duration.is_none()
                || rec.status == "Processing"
                || rec.recorded_account.is_none()
            {
                let url = format!("https://dps.report/getJson?permalink={}", permalink);
                if let Ok(r) = client.get(&url).send().await {
                    if let Ok(json) = r.json::<Value>().await {
                        if rec.success.is_none() {
                            if let Some(s) = json.get("success").and_then(|v| v.as_bool()) {
                                rec.success = Some(s);
                            }
                        }
                        if rec.duration.is_none() {
                            // dps.report's `duration` is a string ("05m 57s 531ms");
                            // reuse the EI fight-duration helper which reads
                            // durationMS / the duration string (the trimmed fight
                            // time, matching what dps.report displays).
                            if let Some(d) = crate::ei_runner::ei_fight_duration(&json) {
                                if d > 0.0 {
                                    rec.duration = Some(d);
                                }
                            }
                        }
                        if rec.status == "Processing" {
                            // EI finished on the server; the log is no longer processing.
                            rec.status = "Completed".to_string();
                        }
                        if rec.recorded_account.is_none() {
                            if let Some(a) = json.get("recordedAccountBy").and_then(|v| v.as_str())
                            {
                                rec.recorded_account = Some(a.to_string());
                            }
                        }
                        if rec.recorded_at.is_none() {
                            if let Some(t) = json.get("timeStartStd").and_then(|v| v.as_str()) {
                                rec.recorded_at = Some(t.to_string());
                            }
                        }
                        if rec.is_cm.is_none() {
                            rec.is_cm = json.get("isCM").and_then(|v| v.as_bool());
                        }
                        if rec.is_lcm.is_none() {
                            // Capture LCM at enrichment time too so every post-upload
                            // record has is_lcm populated without waiting for the
                            // separate repair sweep. dps.report's `isLegendaryCM`
                            // lookup is case-sensitive; for Ura, EI doesn't expose it.
                            // Trust local EVTC parse (HP threshold).
                            let from_dps = is_legendary_cm(&json);
                            let from_local = rec.is_lcm == Some(true);
                            if from_dps || from_local {
                                rec.is_lcm = Some(true);
                            }
                        }
                    }
                }
            }
        }
        updates.insert(rec.file_path.clone(), rec.clone());
    }
    let _ = crate::config::merge_history_updates(&app, &updates);
}

/// Live recovery sweep (frontend-triggered on dps.report offline→online). Mirrors the
/// Wingman recovery pattern: re-check every history record still parked in "Processing"
/// whose dps.report permalink exists. The frontend already polls dps.report status; on
/// recovery it calls this so stuck logs get a fresh deferred re-check instead of waiting
/// for an app restart. No-op when nothing is pending.
pub fn sweep_stuck_processing_on_recovery(app: AppHandle) {
    let snapshot = crate::config::load_history(&app);
    let pending: Vec<(String, String)> = snapshot
        .into_iter()
        .filter(|r| r.status == "Processing" || r.status == "Duplicate")
        // Convergences settle to Completed at upload time (no EI) — skip them.
        .filter(|r| r.is_convergence != Some(true))
        .filter_map(|r| {
            let permalink = r.url.clone()?;
            Some((r.file_name.clone(), permalink))
        })
        .collect();
    if pending.is_empty() {
        return;
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_default();
    for (file_name, permalink) in pending {
        let app_clone = app.clone();
        let client_clone = client.clone();
        schedule_processing_check(app_clone, client_clone, file_name, permalink);
    }
    // Also re-fire any webhooks queued during the outage (Phase A): dps.report is back,
    // so drain the in-memory queue and post to Discord. Spawn so this sync sweep fn
    // doesn't need to await the (async) drain.
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        drain_webhook_recovery_on_recovery(app_clone).await;
    });
}

// ─── Main upload loop ─────────────────────────────────────────────────────────

/// Main upload loop: watches for queued files, parses EI, uploads to dps.report, dispatches webhooks.
pub async fn start_upload_loop(
    app: AppHandle,
    mut rx: Receiver<PathBuf>,
    mut manual_rx: Receiver<PathBuf>,
) {
    let cfg = crate::config::load_config(&app);
    UPLOAD_PAUSED
        .get_or_init(|| AtomicBool::new(false))
        .store(cfg.upload_paused, Ordering::Relaxed);
    set_concurrency(cfg.max_concurrent_uploads);

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .build()
        .unwrap_or_default();

    // Track queue: anything sitting in either channel is "pending". We seed the
    // live queue from what's buffered, then keep it updated as items promote.
    // Drain BOTH channels. Manual uploads (drag/picker/re-upload) are tagged so
    // `upload_file` can exempt them from the sub-min-time auto-skip. Missing-log
    // batches are serialized by their own task and do not use this channel.
    loop {
        tokio::select! {
            // Auto (watcher) path — subject to the min-time skip.
            maybe_path = rx.recv() => {
                let path = match maybe_path { Some(p) => p, None => break };
                spawn_upload(&app, &client, path, false, true, false).await;
                            }
                            // Manual path — never auto-skipped.
                            maybe_path = manual_rx.recv() => {
                                let path = match maybe_path { Some(p) => p, None => continue };
                                spawn_upload(&app, &client, path, true, false, false).await;
            }
        }
    }
}

/// Enqueue one upload and return a handle that completes when the upload task
/// finishes. The missing-log batch awaits that handle so it never runs two
/// uploads concurrently; the normal upload loop ignores the handle.
pub(crate) async fn spawn_upload(
    app: &AppHandle,
    client: &reqwest::Client,
    path: PathBuf,
    manual: bool,
    check_min_fight: bool,
    delete_min_fight: bool,
) -> tauri::async_runtime::JoinHandle<()> {
    let file_path = path.to_string_lossy().to_string();
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    // A manual upload is an explicit user choice: clear any earlier automatic
    // min-fight skip so it is not hidden from the missing-log list.
    if manual {
        let _ = crate::missing_logs::clear_min_fight_skipped(app, &file_path);
    }

    // Dedup guard: if this file is already in-flight (queued/active) in the
    // live queue, don't re-process it — a re-triggered spawn (watcher re-scan,
    // duplicate drag, recovery overlap) would otherwise reset the entry back to
    // "queued" and loop forever. Terminal (done/skipped) entries are allowed to
    // re-enter so genuine retries still work.
    {
        let g = UPLOAD_QUEUE
            .get_or_init(|| Mutex::new(Vec::new()))
            .lock()
            .unwrap();
        if let Some(it) = g.iter().find(|i| i.file_path == file_path) {
            if it.state == "queued" || it.state == "active" {
                            return tauri::async_runtime::spawn(async {});
                        }
        }
    }

    // Register EVERY received file in the live queue IMMEDIATELY — BEFORE any
    // skip/dedup gate — so the footer drawer shows the ENTIRE batch the user
    // dragged, including logs we end up skipping (already in History) or that
    // finish instantly. Clear any stale terminal entry first so a re-processed
    // log doesn't get stuck in "queued".
    queue_remove(&file_path);
    queue_upsert(QueueItem {
        file_path: file_path.clone(),
        file_name: file_name.clone(),
        state: "queued".into(),
    });
    emit_queue(app);

    // 3) Paused? Park as "queued" and wait for resume (Approach A: in-flight
    //    uploads are unaffected). The entry above already marked us "queued".
    if upload_paused() {
        while upload_paused() {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    // 1) Already in History? Skip the re-upload, but keep it visible in the
    //    drawer (state "skipped") for a short window so the user sees the full batch.
    //    Exception: On Hold records are allowed through so recovery can re-process
    //    them in place instead of being skipped (see retryOnHoldLogs).
    let is_on_hold_recovery = crate::config::load_history(&app)
        .iter()
        .any(|r| r.file_path == file_path && r.status == "On Hold");
    if already_in_history(&file_path) && !is_on_hold_recovery {
            emit_skipped(app, &file_path, &file_name);
            return tauri::async_runtime::spawn(async {});
        }

    // 4) Grab a concurrency slot. For logs past the cap this blocks here, so
    //    they stay "queued" in the pill until a slot frees — that's the point.
    let app_clone = app.clone();
    let emit_handle = app.clone(); // separate clone: upload_file consumes app_clone, emit needs its own handle
    let client_ref = client.clone();
    let fp_key = file_path.clone(); // keep an owned copy for the post-upload queue cleanup
    let sem = concurrency_sem();
    if let Some(sem) = sem {
        // Guard against a stuck slot (e.g. after a crash/orphaned permit) so a
        // "queued" entry can never hang forever waiting for a permit that never
        // arrives. After the timeout we drop the item from the queue as done.
        let permit = match tokio::time::timeout(
            Duration::from_secs(60),
            sem.clone().acquire_owned(),
        )
        .await
        {
                    Ok(Ok(p)) => p,
                    _ => {
                        queue_mark_done(&file_path, &emit_handle);
                        return tauri::async_runtime::spawn(async {});
                    }
                };
                // Now we actually hold a slot -> flip to "active" so the pill reflects reality.
                queue_upsert(QueueItem {
                    file_path: file_path.clone(),
                    file_name: file_name.clone(),
                    state: "active".into(),
                });
                emit_queue(&emit_handle);
                return tauri::async_runtime::spawn(async move {
                                    let _permit = permit;
                                    let outcome = upload_file(app_clone, client_ref, path, manual, check_min_fight, delete_min_fight).await;
                                    finish_queue(&fp_key, &emit_handle, outcome);
                                });
                            } else {
                                queue_upsert(QueueItem {
                                    file_path: file_path.clone(),
                                    file_name: file_name.clone(),
                                    state: "active".into(),
                                });
                                emit_queue(&emit_handle);
                                return tauri::async_runtime::spawn(async move {
                                    let outcome = upload_file(app_clone, client_ref, path, manual, check_min_fight, delete_min_fight).await;
                                    finish_queue(&fp_key, &emit_handle, outcome);
                                });
                            }
        }

/// After dps.report accepts an upload but Elite Insights hasn't finished
/// (`jsonAvailable: false`), the record is parked in terminal "Processing" state with
/// the permalink kept. Rather than polling the whole history, schedule ONE deferred
/// re-check of just that URL after EI has had time to run. If it finished, flip the
/// record to Completed (and emit so the UI updates live). Best-effort + timeout-guarded;
/// failures are ignored (the startup self-heal catches anything still pending later).
/// Sub-second nanos of the current instant — cheap entropy without the `rand` crate.
/// More than enough to desync poll timers; not for crypto.
fn jitter_factor() -> f64 {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    (n % 1000) as f64 / 1000.0 // [0, 1)
}

/// Sleep for `base * [0.5, 1.5)` so concurrent re-checks stop firing in lockstep
/// (thundering-herd avoidance). Floored at 1s so it never collapses to ~0.
async fn jittered_sleep(base: u64) {
    let factor = 0.5 + jitter_factor();
    let secs = ((base as f64) * factor).max(1.0) as u64;
    tokio::time::sleep(Duration::from_secs(secs)).await;
}

/// Deferred re-check of a dps.report upload whose Elite Insights run hadn't finished
/// when first seen. Polls `getJson` until EI reports `success`, then flips the record
/// to Completed (emit so the UI updates live). Best-effort + timeout-guarded; failures
/// are ignored (the startup self-heal re-arms anything still pending).
///
/// Thundering-herd guard: the initial delay and every retry are jittered, and retries
/// use exponential backoff (60 -> 120 -> 240 -> capped 300s) so a wave of re-checks
/// spawned at once (launch self-heal, dps.report recovery sweep, batch drop) spreads
/// into a stream instead of stampeding dps.report in lockstep.
fn schedule_processing_check(
    app: AppHandle,
    client: reqwest::Client,
    file_name: String,
    permalink: String,
) {
    const INITIAL_DELAY_SECS: u64 = 90;
    const MAX_POLLS: u32 = 5;
    const BASE_POLL_SECS: u64 = 60;
    const MAX_POLL_SECS: u64 = 300; // cap so backoff can't run away
    tauri::async_runtime::spawn(async move {
        // Initial wait + jitter: give EI time to produce the report.
        jittered_sleep(INITIAL_DELAY_SECS).await;
        for i in 0..MAX_POLLS {
            let url = format!("https://dps.report/getJson?permalink={}", permalink);
            let Ok(r) = client.get(&url).send().await else {
                break;
            };
            let Ok(json) = r.json::<Value>().await else {
                break;
            };
            // Elite Insights finished once `success` is present in the response.
            let finished = json.get("success").is_some();
            if finished {
                // Compute the updated record on a snapshot copy, then merge under
                // the history lock so a concurrent upload's write isn't clobbered.
                let mut updates: std::collections::HashMap<String, crate::uploader::UploadRecord> =
                    std::collections::HashMap::new();
                let mut snapshot = crate::config::load_history(&app);
                let mut emit_rec: Option<crate::uploader::UploadRecord> = None;
                for rec in snapshot.iter_mut() {
                    if rec.file_name != file_name {
                        continue;
                    }
                    if let Some(s) = json.get("success").and_then(|v| v.as_bool()) {
                        rec.success = Some(s);
                    }
                    if rec.duration.is_none() {
                        // dps.report's `duration` is a string ("05m 57s 531ms");
                        // reuse the EI fight-duration helper which reads
                        // durationMS / the duration string (the trimmed fight
                        // time, matching what dps.report displays).
                        if let Some(d) = crate::ei_runner::ei_fight_duration(&json) {
                            if d > 0.0 {
                                rec.duration = Some(d);
                            }
                        }
                    }
                    if rec.is_cm.is_none() {
                        rec.is_cm = json.get("isCM").and_then(|v| v.as_bool());
                    }
                    let boss_l_for_qp = rec
                        .boss_name
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .replace(|c: char| !c.is_ascii_alphanumeric(), "");
                    // Local EVTC fallback: dps.report's isCM can be wrong for
                    // newer bosses (e.g. Vloxx CM) that don't emit statechange 35
                    // on dps.report's end. Try the local parse (health threshold).
                    if rec.is_cm == Some(false) && boss_cm_eligible(&boss_l_for_qp) {
                        let local_cm = if !rec.file_path.is_empty() {
                            std::fs::read(&rec.file_path)
                                .ok()
                                .map(|bytes| crate::evtc_parser::parse_is_cm(&bytes))
                        } else {
                            None
                        };
                        if local_cm == Some(Some(true)) {
                            rec.is_cm = Some(true);
                        }
                    }
                    // Quick Play: fall back to dps.report's presentInstanceBuffs only when
                    // the local EVTC buff-scan and EI enrich both came up short (None).
                    // The local scan is authoritative for QP-eligible bosses.
                    if rec.is_quick_play.is_none() && quick_play_boss(&boss_l_for_qp) {
                        // Check presentInstanceBuffs — dps.report's getJson response includes
                        // this array of [buffId, stacks, phaseIdx]. The QP buffs are
                        // 77676 (Quickplay Boost) and 79492 (Quickplay Morale).
                        if let Some(buffs) =
                            json.get("presentInstanceBuffs").and_then(|v| v.as_array())
                        {
                            for entry in buffs {
                                if let Some(arr) = entry.as_array() {
                                    if let Some(id) = arr.first().and_then(|v| v.as_u64()) {
                                        if crate::ei_ids::QUICK_PLAY_BUFF_IDS.contains(&(id as u32)) {
                                            rec.is_quick_play = Some(true);
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // Always apply dps.report's authoritative LCM verdict for
                    // LCM-eligible bosses. Unlike the `is_none()` guard used for
                    // is_cm, we do NOT skip when is_lcm is already Some(false): the
                    // local EVTC parse can't see Ura's LCM (arcdps doesn't emit
                    // statechange 36 for it), so a fresh upload lands at
                    // is_lcm=Some(false) and would stay wrong until the user opened
                    // Stats. dps.report's isLegendaryCM is authoritative here.
                    // IMPORTANT: For Ura, EI doesn't expose isLegendaryCM in JSON,
                    // so trust local EVTC parse (HP threshold) over is_legendary_cm helper.
                    let boss_l = rec
                        .boss_name
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .replace(|c: char| !c.is_ascii_alphanumeric(), "");
                    let lcm_eligible =
                        rec.is_convergence == Some(true) || boss_lcm_eligible(&boss_l);
                    if lcm_eligible {
                        let from_dps = is_legendary_cm(&json);
                        let from_local_record = rec.is_lcm == Some(true);
                        // Also check local EVTC parse for LCM (HP threshold detection)
                        let local_lcm: Option<Option<bool>> = if !rec.file_path.is_empty() {
                            std::fs::read(&rec.file_path)
                                .ok()
                                .map(|bytes| crate::evtc_parser::parse_is_lcm(&bytes))
                        } else {
                            None
                        };
                        let local_says_lcm = local_lcm == Some(Some(true));
                        eprintln!("[DPS_POLL_LCM] boss={} lcm_eligible={} from_dps={} from_local_rec={} local_evtcm={:?} local_says={} rec.is_lcm_before={:?}",
                            boss_l, lcm_eligible, from_dps, from_local_record, local_lcm, local_says_lcm, rec.is_lcm);
                        if from_dps || from_local_record || local_says_lcm {
                            rec.is_lcm = Some(true);
                            eprintln!("[DPS_POLL_LCM] ✓ Set LCM=true for {}", rec.file_name);
                        } else {
                            eprintln!(
                                "[DPS_POLL_LCM] ✗ NOT setting LCM for {} - keeping rec.is_lcm={:?}",
                                rec.file_name, rec.is_lcm
                            );
                        }
                    }
                    // Ura CM/LCM: detect health regeneration (AHR badge)
                    let is_ura_poll = rec.boss_name.as_deref().map_or(false, |name| {
                        let n = name.to_lowercase();
                        n.contains("ura")
                            && (n.contains("steamshrieker")
                                || n == "ura"
                                || n.contains("godscream"))
                    });
                    if is_ura_poll && (rec.is_cm == Some(true) || rec.is_lcm == Some(true)) {
                        let has_healed =
                            json.get("phases")
                                .and_then(|v| v.as_array())
                                .map_or(false, |phases| {
                                    phases.iter().any(|p| {
                                        let name =
                                            p.get("name").and_then(|n| n.as_str()).unwrap_or("");
                                        name == "100% - 1%"
                                            || name.contains("100% - 1%")
                                            || name == "Healed"
                                            || name.to_lowercase().contains("healed")
                                            || name.contains("100%") && name.contains("1%")
                                    })
                                });
                        if has_healed {
                            rec.ura_health_regen = Some("AHR".to_string());
                            eprintln!("[AHR] ✓ Set AHR from dps.poll for {:?}", rec.boss_name);
                        }
                    }

                    // Harvest Temple Dragon Council backstop for "Processing" records
                    // that finished via this deferred poll (the Step-7e fetch never
                    // runs for them). Pure mappers over the same getJson we just read.
                    // Only valid for The Dragonvoid — never populate it for other
                    // bosses (e.g. Whisper/Fraenir of Jormag also carry "jormag"
                    // phases and would otherwise get a spurious Dragon Council).
                    let boss_l = rec
                        .boss_name
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .replace(|c: char| !c.is_ascii_alphanumeric(), "");
                    let is_dv = is_dragonvoid_boss(&boss_l);
                    if is_dv && rec.bosses_hp.is_none() {
                        if let Some(dragons) =
                            crate::evtc_parser::dragon_phase_state_with_success(&json, rec.success)
                        {
                            rec.bosses_hp = Some(dragons);
                        }
                    }
                    if is_dv && rec.bosses_phases.is_none() {
                        // Use rec.success if known, otherwise fall back to the
                        // getJson response's own `success` field. This mirrors
                        // how dragon_phase_state_with_success already resolves
                        // the success flag (evtc_parser.rs:756).
                        let success = rec
                            .success
                            .or_else(|| json.get("success").and_then(|v| v.as_bool()))
                            .unwrap_or(false);
                        if let Some(phases) =
                            crate::evtc_parser::dragon_phase_full_with_adds(&json, success, None)
                        {
                            rec.bosses_phases = Some(phases);
                        }
                    }
                    // Story steps are linear (no win/lose). dps.report may report
                    // `success:false` (or leave it null) for them — treat a finished
                    // story log as a completed step (true) so the UI shows "Completed",
                    // never "Fail"/"Unknown".
                    if rec.map_id.map(is_story_map_id).unwrap_or(false) {
                        rec.success = Some(true);
                    } else if let Some(s) = json.get("success").and_then(|v| v.as_bool()) {
                        rec.success = Some(s);
                    }
                    if rec.status == "Processing" || rec.status == "Duplicate" {
                        rec.status = "Completed".to_string();
                    }
                    updates.insert(rec.file_path.clone(), rec.clone());
                    emit_rec = Some(rec.clone());
                }
                let _ = crate::config::merge_history_updates(&app, &updates);
                // Re-emit the updated record so the UI's live feed flips the badge.
                if let Some(rec) = emit_rec {
                    let _ = app.emit("upload-status", rec);
                }
                return; // resolved — stop polling
            }
            // Exponential backoff: 60 -> 120 -> 240 -> capped 300s, jittered.
            let base = BASE_POLL_SECS.saturating_mul(1u64 << i).min(MAX_POLL_SECS);
            jittered_sleep(base).await;
        }
    });
}

/// Wait (cooperatively, without blocking the async runtime) until `path` stops
/// growing — i.e. the GW2/arcdps writer has finished flushing the .evtc/.zevtc.
/// We poll file SIZE (two consecutive equal reads => writer paused => done) rather
/// than the old fragile Windows write-open trick, which churned disk and could
/// spuriously fail. Yields to the tokio runtime between polls via tokio::time::sleep.
async fn wait_for_file_stability(path: &std::path::Path) {
    let mut last_size = 0u64;
    let mut stable_checks = 0u32;
    for _ in 0..30 {
        if let Ok(metadata) = std::fs::metadata(path) {
            let current_size = metadata.len();
            if current_size > 0 && current_size == last_size {
                stable_checks += 1;
                if stable_checks >= 2 {
                    break;
                }
            } else {
                last_size = current_size;
                stable_checks = 0;
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

// ─── Per-file upload logic ────────────────────────────────────────────────────

fn is_min_fight_duration(duration_seconds: Option<f64>, min_log_seconds: f64) -> bool {
    min_log_seconds > 0.0
        && duration_seconds
            .map(|d| d > 0.0 && d < min_log_seconds)
            .unwrap_or(false)
}

async fn upload_file(
    app: AppHandle,
    client: reqwest::Client,
    path: PathBuf,
    manual: bool,
    check_min_fight: bool,
    delete_min_fight: bool,
) -> UploadOutcome {
    let file_path = path.to_string_lossy().to_string();
    let file_name = path
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    if is_cancelled(&file_path) {
            clear_cancelled(&file_path);
            queue_remove(&file_path);
            return UploadOutcome::Cancelled;
        }

    let file_mod_time = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .map(|t| {
            let datetime: chrono::DateTime<chrono::Local> = t.into();
            datetime.format("%Y-%m-%d %H:%M:%S").to_string()
        })
        .unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string());

            let cfg = crate::config::load_config(&app);

            // Helper for shared file reading on Windows
    fn read_file_shared(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
        use std::fs::OpenOptions;
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(7); // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
        }
        let mut file = options.open(path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    // 1. Wait for stability first, so the file has been fully written by ArcDPS.
    wait_for_file_stability(&path).await;

    // Min-fight is checked below, after the full file has been parsed. The
    // fast duration helper can stop at the first combat-end marker (or mistake
    // ordinary statechanges for log markers), so it must never decide whether
    // to skip a valid log. The full parse below is authoritative.

    // 2. Read file bytes
    let mut file_bytes_opt: Option<Vec<u8>> = None;
    for _ in 0..5 {
        match read_file_shared(&path) {
            Ok(b) if !b.is_empty() => {
                file_bytes_opt = Some(b);
                break;
            }
            _ => tokio::time::sleep(Duration::from_millis(1000)).await,
        }
    }

    let mut record = UploadRecord {
        file_name: file_name.clone(),
        file_path: file_path.clone(),
        timestamp: file_mod_time.clone(),
        status: "Uploading".to_string(),
        stage: Some("Reading".to_string()),
        url: None,
        boss_name: None,
        success: None,
        duration: None,
        is_cm: None,
        cm_verified: None,
        is_lcm: None,
        num_players: None,
        players: None,
        error_msg: None,
        boss_hp_left: None,
        ca_arms: None,
        twin_largos: None,
        eyes: None,
        voice_claw: None,
        aetherblade: None,
        old_lions_court: None,
        diagnostics: None,
        is_convergence: None,
        is_wvw: None,
        wvw_enemy_count: None,
        recorded_account: None,
        recorded_at: None,
        boss_duration: None,
        group_dps: None,
        is_quick_play: None,
        is_story: None,
        map_id: None,
        notes: Vec::new(),
        wingman_status: None,
        wingman_account: None,
        discord_pending: None,
        vl_rank: None,
        boss_icon: None,
        instance_name: None,
        bosses_hp: None,
        bosses_phases: None,
        local_fallback: false,
        dragonvoid_add_evidence: None,
        cerus_empowered_stacks: None,
        kaineng_phases: None,
        ura_health_regen: None,
        ei_done: None,
        upload_done: None,
        ei_log_id: None,
                ei_version: None,
                is_favorite: None,
                cm_source: None,
                lcm_source: None,
                qp_source: None,
            };

            let mut diag = Diagnostics::new(file_name.clone(), &path);

    let file_bytes = match file_bytes_opt {
        Some(b) => b,
        None => {
            diag.file_read_success = false;
            diag.file_read_error =
                Some("Could not read file (locked or empty after retries)".into());
            diag.determine_cause();
            record.status = "Failed".to_string();
            record.diagnostics = Some(diag.clone());
            record.error_msg = Some(format!(
                "{} — Likely cause: {}",
                "Could not read file (locked or empty)", diag.likely_cause
            ));
            let _ = crate::config::add_to_history(&app, record.clone());
                        let _ = app.emit("upload-status", record.clone());
                        // Emit diagnostics for debugging
                        let _ = app.emit("upload-diagnostics", diag);
                        return UploadOutcome::Failed;
                    }
                };

    // Pre-emptive skip check: parse the full file and check min fight time.
    // NOTE: a MANUAL upload (drag/picker/re-upload) is exempt — the user explicitly
    // chose that file, so we must never silently drop it. A short CA wipe, for
    // example, would otherwise be permanently blacklisted into deleted_paths.json
    // and then BOTH drag and the watcher would skip it forever (see issue where CA
    // logs stopped being picked up). For auto (watcher) uploads we still skip or
    // delete a too-short log, but we do NOT persist it to deleted_paths — only record
    // a min-fight skip/deletion for the missed-log scan. Persisting to deleted_paths
    // here is what created the silent ban loop.
    let local_duration = evtc_parser::parse_full_fight_duration(&file_bytes)
            .or_else(|| evtc_parser::parse_duration(&file_bytes));

    if (check_min_fight || delete_min_fight) && !manual && cfg.min_log_seconds > 0.0 {
        if let Some(d) = local_duration {
            if is_min_fight_duration(Some(d), cfg.min_log_seconds) {
                if delete_min_fight {
                    // Remove the short log and clear the skip marker so a re-scan
                    // will not show it again.
                    match crate::missing_logs::delete_short_log_file(
                        &file_path,
                        &cfg.logs_directory,
                    ) {
                        Ok(()) => {
                            let _ = crate::missing_logs::clear_min_fight_skipped(&app, &file_path);
                            record.status = "Deleted".to_string();
                            record.error_msg = Some(format!(
                                "Deleted: min fight {:.1}s (limit {:.0}s)",
                                d, cfg.min_log_seconds
                            ));
                            let _ = app.emit("upload-status", record.clone());
                            queue_mark_skipped(&file_path, &app);
                            return UploadOutcome::Skipped;
                        }
                        Err(e) => {
                            record.status = "Failed".to_string();
                            record.error_msg = Some(e.clone());
                            let _ = app.emit("upload-status", record.clone());
                            queue_mark_failed(&file_path, &app);
                            return UploadOutcome::Failed;
                        }
                    }
                }

                // Too short for an auto upload: skip this event and record it as a
                // min-fight skip so the missed-log scan can count it. This is not a
                // deleted_paths ban; the full parse above is authoritative, so valid
                // logs are never mis-skipped.
                let _ = crate::missing_logs::mark_min_fight_skipped(
                    &app,
                    &file_path,
                    Some(d),
                    Some(cfg.min_log_seconds),
                );
                record.status = "Skipped".to_string();
                record.error_msg = Some(format!(
                    "Min fight: {:.1}s (limit {:.0}s)",
                    d, cfg.min_log_seconds
                ));
                let _ = app.emit("upload-status", record.clone());
                queue_mark_skipped(&file_path, &app);
                return UploadOutcome::Skipped;
            }
        }
    }


    // Now emit the "Queued" status so the UI knows we are uploading it
    record.stage = Some("Queued".to_string());
    let _ = app.emit("upload-status", record.clone());

    record.stage = Some("Reading".to_string());
    let _ = app.emit("upload-status", record.clone());

    // ── Diagnostics: analyze file structure ──────────────────────────────────
    diag.file_read_success = true;
    diag.file_size = file_bytes.len();
    diag.magic_bytes = Diagnostics::hex_dump(&file_bytes[..std::cmp::min(4, file_bytes.len())], 4);
    diag.is_zevtc = file_bytes.starts_with(b"PK\x03\x04");
    diag.first_256_bytes = Diagnostics::hex_dump(&file_bytes, 256);
    if file_bytes.len() > 256 {
        diag.last_256_bytes = Some(Diagnostics::hex_dump(
            &file_bytes[file_bytes.len() - 256..],
            256,
        ));
    }

    let diag_bytes = if diag.is_zevtc {
        crate::evtc_parser::extract_zip(&file_bytes).unwrap_or_else(|_| file_bytes.clone())
    } else {
        file_bytes.clone()
    };

    if diag_bytes.len() >= 4 {
        diag.header_valid = diag_bytes.starts_with(b"EVTC");
        if diag_bytes.len() > 12 {
            diag.revision = diag_bytes[12];
        }
    }

    // Try to get agent count from header
    if diag_bytes.len() >= 20 && diag_bytes.starts_with(b"EVTC") {
        let revision = diag_bytes[12];
        let header_end = if revision == 0 { 15 } else { 16 };
        if diag_bytes.len() >= header_end + 4 {
            diag.agent_count = Some(u32::from_le_bytes([
                diag_bytes[header_end],
                diag_bytes[header_end + 1],
                diag_bytes[header_end + 2],
                diag_bytes[header_end + 3],
            ]));
        }
    }

    // Run all local EVTC parses inside catch_unwind so a panic on an oversized /
    // pathological log degrades to a "Failed" card with an error message instead
    // of crashing the whole app (P1).
    let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let local_players_result = evtc_parser::parse_players(&file_bytes);
        let boss_hp_left_local = evtc_parser::parse_boss_hp(&file_bytes);
        let local_boss_id = evtc_parser::parse_boss_id(&file_bytes);
        let local_wvw_map_id = evtc_parser::parse_wvw_map_id(&file_bytes);
        let local_duration = evtc_parser::parse_boss_fight_duration(&file_bytes)
            .or_else(|| evtc_parser::parse_full_fight_duration(&file_bytes))
            .or_else(|| evtc_parser::parse_duration(&file_bytes));
        let local_is_cm = evtc_parser::parse_is_cm(&file_bytes);
        let local_is_lcm = evtc_parser::parse_is_lcm(&file_bytes);
        let local_is_quick_play = evtc_parser::parse_is_quick_play(&file_bytes);
        (
            local_players_result,
            boss_hp_left_local,
            local_boss_id,
            local_wvw_map_id,
            local_duration,
            local_is_cm,
            local_is_lcm,
            local_is_quick_play,
        )
    }));

    let (
        local_players_result,
        boss_hp_left_local,
        local_boss_id,
        local_wvw_map_id,
        local_duration,
        local_is_cm,
        local_is_lcm,
        local_is_quick_play,
    ) = match parsed {
        Ok(v) => v,
        Err(_) => {
            diag.determine_cause();
            record.status = "Failed".to_string();
            record.diagnostics = Some(diag.clone());
            record.error_msg = Some(
                            "Parsing failed on this log (likely too large or malformed). The app stayed alive; try re-uploading."
                                .to_string(),
                        );
            let _ = app.emit("upload-status", record.clone());
                        let _ = app.emit("upload-diagnostics", diag);
                        return UploadOutcome::Failed;
                    }
                };

                // Capture parse errors in diagnostics
    let local_players = match &local_players_result {
        Err(e) => {
            diag.parse_players_error = Some(e.clone());
            diag.determine_cause();
            record.status = "Failed".to_string();
            record.diagnostics = Some(diag.clone());
            record.error_msg = Some(format!(
                "Parse error: {} — Likely cause: {}",
                e, diag.likely_cause
            ));
            let _ = app.emit("upload-status", record.clone());
                        let _ = app.emit("upload-diagnostics", diag);
                        return UploadOutcome::Failed;
                    }
                    Ok(players) => players
            .iter()
            .map(|p| PlayerInfo {
                display_name: p.character_name.clone(),
                account: p.account_name.clone(),
                profession: p.profession,
                elite_spec: p.elite_spec,
                subgroup: p.subgroup,
                role: String::new(),
                dps: None,
                cleave_dps: None,
            })
            .collect::<Vec<PlayerInfo>>(),
    };

    // WvW detection: boss name or local boss id in WvW map range.
    let boss_id_opt = local_boss_id.as_ref().map(|(id, _)| *id);
    let boss_name_opt = local_boss_id.as_ref().and_then(|(_, n)| n.clone());
    let is_wvw = boss_name_opt
        .as_deref()
        .map(|n| {
            let l = n.to_lowercase();
            l.contains("world vs world")
                || l.contains("wvw")
                || l.contains("enemy players")
                || l.contains("enemy player")
        })
        .unwrap_or(false)
        || boss_id_opt
            .map(|id| matches!(id, 38 | 95 | 96 | 1099 | 968 | 899))
            .unwrap_or(false)
        || local_wvw_map_id
            .map(|id| matches!(id, 38 | 95 | 96 | 1099 | 968 | 899))
            .unwrap_or(false);
    record.is_wvw = Some(is_wvw);
    if is_wvw {
        record.boss_name = Some("World vs World".to_string());
        record.boss_icon = Some("wvw".to_string());
        if let Some(mid) = local_wvw_map_id {
            record.map_id = Some(mid);
        }
    }
    if !is_wvw {
        if let Some((boss_id, boss_name)) = local_boss_id {
            // Prefer the real boss name read from the agent table (correctly
            // disambiguates shared-strike ids like Icebrood Saga 22521 = Fraenir
            // vs Boneskinner). Fall back to the id->name map if the agent name
            // is missing for some reason.
            record.boss_name =
                boss_name.or_else(|| Some(evtc_parser::get_boss_name_from_id(boss_id)));
            // Harvest Temple (boss_id 43488) is The Dragonvoid — a CM-only strike
            // whose agent-table name is a per-dragon NPC (e.g. "Jormag"), not a
            // recognizable encounter key. Override to the canonical strike name so
            // that bossCmEligible(), icon resolution, and the CM badge all work
            // before EI enrichment arrives.
            if boss_id == 43488 {
                record.boss_name = Some("The Dragonvoid".to_string());
                record.boss_icon = Some("dragonvoid".to_string());
            }
        }
    }
    let mut is_conv = false;
    if diag_bytes.len() >= 15 && diag_bytes.starts_with(b"EVTC") {
        let raw_id = u16::from_le_bytes([diag_bytes[13], diag_bytes[14]]);
        is_conv =
            raw_id == 1523 || raw_id == 1527 || raw_id == 1562 || raw_id == 1571 || raw_id == 1629;
    }
    record.is_convergence = Some(is_conv);
    // Provisional duration (rough EVTC span) shown while uploading. This is a
    // placeholder only — Step 4 replaces it with the accurate dps.report/EI time.
    // For convergences: use full fight duration (total convergence time) and
    // separately capture boss fight duration for the boss time display.
    if is_conv {
        let total_duration = evtc_parser::parse_full_fight_duration(&file_bytes)
            .or_else(|| evtc_parser::parse_duration(&file_bytes));
        let boss_duration = evtc_parser::parse_boss_fight_duration(&file_bytes);
        record.duration = total_duration.or(local_duration);
        record.boss_duration = boss_duration;
    } else {
        record.duration = None;
    }
    // EI-first: for non-convergence logs, EI will overwrite mode/HP/success
    // shortly after. Keep local values only as provisional placeholders or for
    // convergence fallback where dps.report never runs EI.
    let clean_local = record
        .boss_name
        .as_deref()
        .unwrap_or("")
        .to_lowercase()
        .replace(|c: char| !c.is_ascii_alphanumeric(), "");
    record.is_cm = if is_conv || boss_cm_eligible(&clean_local) {
        local_is_cm
    } else {
        None
    };
    let lcm_eligible_local = is_conv || boss_lcm_eligible(&clean_local);
    record.is_lcm = if lcm_eligible_local {
        local_is_lcm
    } else {
        None
    };
    // Quick Play is only meaningful for a specific Fractal/Raid allowlist. For
    // non-Quick-Play bosses we suppress the local buff-scan and let EI fill the
    // field later; for convergences we still allow local detection on supported
    // bosses.
    record.is_quick_play = if !is_conv && quick_play_boss(&clean_local) {
        local_is_quick_play
    } else {
        None
    };
    if is_conv {
        if let Some(hp) = boss_hp_left_local {
            record.boss_hp_left = Some(hp);
            record.success = Some(hp <= SUCCESS_HP_THRESHOLD);
        }
    }
    if let Some(meta) = &local_players_result.as_ref().ok().and_then(|_| {
        // Since players parsed successfully, let's re-run parse_local_fallback to get the full meta struct
        crate::evtc_parser::parse_local_fallback(&file_bytes)
    }) {
        record.cerus_empowered_stacks = meta.cerus_empowered_stacks;
    }

    if !local_players.is_empty() {
        record.players = Some(local_players.clone());
        record.num_players = Some(local_players.len() as u32);
    }
    record.diagnostics = Some(diag.clone());

    // ── PARALLEL PIPELINE: EI Parse + dps.report Upload ─────────────────────
    // EI runs in a blocking task while the local record is prepared, then the
    // single dps.report POST happens once in Step 3. The HTTP request is bounded
    // by the upload semaphore and the EI process by the EI semaphore/per-path
    // lock, so concurrent uploads cannot spawn unlimited heavy .NET processes.
    let mut ei_parsed: Option<serde_json::Value> = None;
    let mut ei_duration_set = false;
    let mut ei_join_handle: Option<
        tauri::async_runtime::JoinHandle<Result<serde_json::Value, String>>,
    > = None;

    if crate::ei_runner::ei_enabled() && record.is_convergence != Some(true) {
        if let Ok(permit) = crate::ei_semaphore().acquire().await {
            let base = std::path::Path::new(&record.file_path);
            if let Some(local_path) = base.parent() {
                let evtc = local_path.join(record.file_name.clone());
                if crate::ei_runner::check_dotnet_runtime().is_ok() {
                    let app_clone = app.clone();
                    ei_join_handle = Some(tauri::async_runtime::spawn_blocking(move || {
                        let _permit = permit;
                        let _lock = crate::ei_lock_for(&evtc);
                        let _guard = _lock.lock().unwrap_or_else(|e| e.into_inner());
                        crate::ei_runner::run_ei(&app_clone, &evtc)
                    }));
                }
            }
        }
    }

    if ei_join_handle.is_some() {
        record.ei_done = Some(false);
        record.upload_done = Some(false);
        record.stage = Some("Parsing".to_string());
        let _ = app.emit("upload-status", record.clone());
    }

    let config = crate::config::load_config(&app);
    let use_backup = config.use_backup_dps;
    // Detect Wingman account (primary or alt) for this log.
    if config.wingman_enabled {
        let matched: Vec<String> = config
            .wingman_accounts
            .iter()
            .filter(|a| {
                local_players
                    .iter()
                    .any(|p| p.account.eq_ignore_ascii_case(a))
            })
            .cloned()
            .collect();
        let detected = if matched.len() == 1 {
            Some(matched[0].clone())
        } else {
            config.wingman_accounts.first().cloned()
        };
        record.wingman_account = detected;
    }
    let both_down = dps_report_down() && (backup_dps_down() || !use_backup);
    if both_down {
        record.status = "On Hold".to_string();
        record.error_msg = Some(if !use_backup {
            "dps.report is down — backup domain disabled in settings; upload paused, will retry automatically.".to_string()
        } else {
            "dps.report and b.dps.report are both down (confirmed by health check) — upload paused, will retry automatically.".to_string()
        });
        record.stage = None;
        record.upload_done = Some(true);
        record.diagnostics = Some(diag.clone());
        let _ = crate::config::add_to_history(&app, record.clone());
        let _ = app.emit("upload-status", record.clone());
        if let Some(handle) = ei_join_handle {
            if let Ok(Ok(raw)) = handle.await {
                crate::ei_runner::store_local_ei_report(&app, &record.file_path, raw);
                if let Some(dir) = std::path::Path::new(&record.file_path).parent() {
                    crate::ei_runner::cleanup_leftover_ei_files(dir);
                }
                record.ei_done = Some(true);
            } else {
                record.ei_done = Some(true);
            }
        }
        let _ = app.emit("upload-diagnostics", diag);
                return UploadOutcome::OnHold;
            }

            record.stage = Some("Uploading".to_string());
    if ei_join_handle.is_none() {
        record.ei_done = None;
        record.upload_done = None;
    }
    let _ = app.emit("upload-status", record.clone());

    if let Some(ei_handle) = ei_join_handle {
        let ei_result = ei_handle.await;
        match ei_result {
            Ok(Ok(raw)) => {
                crate::ei_runner::enrich_record_from_ei(&mut record, &raw);
                ei_parsed = Some(raw);
                record.local_fallback = true;
                record.ei_done = Some(true);
                ei_duration_set = true;
                crate::ei_runner::store_local_ei_report(
                    &app,
                    &record.file_path,
                    ei_parsed.clone().unwrap(),
                );
                // Clean up arcdps sidecar files generated by EI.
                let cleanup_dir = std::path::Path::new(&record.file_path)
                    .parent()
                    .map(|p| p.to_path_buf());
                if let Some(dir) = cleanup_dir {
                    crate::ei_runner::cleanup_leftover_ei_files(&dir);
                }
            }
            _ => {
                record.ei_done = Some(true);
            }
        }
        let _ = app.emit("upload-status", record.clone());
    }
    // The single dps.report POST happens in Step 3 below.
    // If the file is too small (under 15 KB), prevent upload and show custom GG error
    if file_bytes.len() < 15360 {
        record.status = "Failed".to_string();
        record.error_msg = Some("Log too short to parse: This encounter ended too quickly (likely a fast /gg or instant wipe). Neither the app nor dps.report could process this file.".to_string());
        diag.determine_cause();
        record.diagnostics = Some(diag.clone());
        let _ = crate::config::add_to_history(&app, record.clone());
        let _ = app.emit("upload-status", record.clone());
                let _ = app.emit("upload-diagnostics", diag);
                return UploadOutcome::Failed;
            }

            // ── Step 3: Upload to dps.report ─────────────────────────────────────────
    // Global-outage short-circuit (Approach B). If the periodic dps.report health
    // check flagged a confirmed outage, skip the doomed network POST entirely and
    // park the log as On Hold. The local EVTC parse already populated boss/HP%/time/
    // players, so the card still shows full context. This avoids a wave of fruitless
    // 502s (and the backoff churn) during a known outage; Approach A's per-response
    // 5xx→On Hold path still covers any 5xx that slips past the flag. Recovery re-queues
    // On Hold logs (retryOnHoldLogs) the moment the health check flips back online.
    // Approach B (global outage short-circuit): if the primary is confirmed down AND
    // the backup is also down (or fallback disabled), skip the doomed network POST and
    // park as On Hold. If the backup is reachable we route there instead (no park).
    let config = crate::config::load_config(&app);
    let use_backup = config.use_backup_dps;
    // Detect Wingman account (primary or alt) for this log.
    if config.wingman_enabled {
        let matched: Vec<String> = config
            .wingman_accounts
            .iter()
            .filter(|a| {
                local_players
                    .iter()
                    .any(|p| p.account.eq_ignore_ascii_case(a))
            })
            .cloned()
            .collect();
        let detected = if matched.len() == 1 {
            Some(matched[0].clone())
        } else {
            config.wingman_accounts.first().cloned()
        };
        record.wingman_account = detected;
    }
    let both_down = dps_report_down() && (backup_dps_down() || !use_backup);
    if both_down {
        record.status = "On Hold".to_string();
        record.error_msg = Some(if !use_backup {
            "dps.report is down — backup domain disabled in settings; upload paused, will retry automatically.".to_string()
        } else {
            "dps.report and b.dps.report are both down (confirmed by health check) — upload paused, will retry automatically.".to_string()
        });
        record.stage = None;
        record.diagnostics = Some(diag.clone());
        let _ = crate::config::add_to_history(&app, record.clone());
        let _ = app.emit("upload-status", record.clone());
        return UploadOutcome::OnHold;
    }

    record.stage = Some("Uploading".to_string());
    // user opted out (use_backup_dps == false) — in which case we never route there.
    let use_backup = config.use_backup_dps;

    // Emit the Uploading stage BEFORE the network POST so the card flips off
    // "Parsing" during the upload. Without this the UI stays pinned on "Parsing"
    // for the whole upload and only refreshes once the POST returns (jumping
    // straight to the resolved card) — the local parse already happened at the
    // start, so the visible pipeline should read Parsing -> Uploading -> Resolved.
    let _ = app.emit("upload-status", record.clone());

    let mut attempt = 0;
    let max_attempts = config.max_upload_retries.saturating_add(1); // 1 initial + N retries
    loop {
        attempt += 1;
        let part = multipart::Part::bytes(file_bytes.clone())
            .file_name(file_name.clone())
            .mime_str("application/octet-stream")
            .unwrap_or_else(|_| multipart::Part::bytes(vec![]));

        let mut form = multipart::Form::new().part("file", part);
        if !config.dps_report_token.is_empty() {
            form = form.text("userToken", config.dps_report_token.clone());
        }
        form = form.text("json", "1");

        let mut should_retry = false;
        let mut retry_reason = String::new();

        match client
            .post(active_dps_endpoint(use_backup))
            .multipart(form)
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                diag.upload_response_status = Some(resp.status().as_u16());
                diag.upload_response_body = None;

                match resp.json::<DpsUploadResponse>().await {
                    Ok(report) => {
                        record.status = "Completed".to_string();
                        reset_consecutive_5xx();
                        crate::uploader::set_dps_report_down(false);
                        record.url = Some(report.permalink.clone());
                        record.error_msg = None;

                        // ── LOCAL EI RESULT CACHE ──
                        // The bundled EI was already run during the Parsing stage and
                        // its result captured; cache it now under the permalink so
                        // opening Stats/Mechanics later needs no dps.report getJson.
                        if crate::ei_runner::ei_enabled() {
                            // Fix 3a: take() ownership instead of cloning. The full
                            // EI Value (2-34 MB) must not live in BOTH `ei_parsed` and
                            // the EI_CACHE Vec at once — that doubled peak RAM per upload
                            // (the 1.6 GB bloat). store_ei_report keeps one in-RAM copy
                            // and gzips one to disk; this hands off the only live copy.
                            if let Some(raw) = ei_parsed.take() {
                                crate::ei_runner::store_ei_report(&app, &report.permalink, raw);
                            }
                        }

                        // ── Step 3b: Story-instance detection + processing state ──

                        // and returns a generic `boss: "DPS.Report"` with no real name.
                        // Classify off the map id so we always have a proper name + the
                        // "Personal Story" grouping bucket, regardless of language/EI version.
                        let evtc_boss_id = report
                            .evtc
                            .as_ref()
                            .and_then(|e| e.get("bossId"))
                            .and_then(|v| v.as_u64())
                            .map(|n| n as u16);
                        let enc_boss_id = report
                            .encounter
                            .as_ref()
                            .and_then(|e| e.get("bossId"))
                            .and_then(|v| v.as_u64())
                            .map(|n| n as u16);
                        let story_id = enc_boss_id.or(evtc_boss_id);
                        if let Some(sid) = story_id {
                            if is_story_map_id(sid) {
                                record.is_story = Some(true);
                                record.map_id = Some(sid);
                                // Always rename to the real instance name. The local EVTC
                                // parser pre-fills story logs with the "Encounter <mapid>"
                                // fallback (non-None), so an is_none() guard would never fire.
                                // dps.report only returns "DPS.Report" for story logs, so our
                                // canonical name must win unconditionally.
                                record.boss_name = Some(story_map_name(sid));
                            }
                        }
                        // WvW: capture map id from dps.report bossId if missing.
                        if record.is_wvw == Some(true) && record.map_id.is_none() {
                            if let Some(sid) = story_id {
                                record.map_id = Some(sid);
                            }
                        }
                        // WvW: capture map id from dps.report bossId if missing.
                        if record.is_wvw == Some(true) && record.map_id.is_none() {
                            if let Some(sid) = story_id {
                                record.map_id = Some(sid);
                            }
                        }
                        // ── Convergences: finalize locally, skip the Elite Insights wait ──
                        // dps.report does NOT run Elite Insights on convergences, so the upload
                        // response always reports `jsonAvailable:false`. The block below would
                        // otherwise park the log in "Processing" and wait its full ~5-min backoff.
                        // We already have everything from the local EVTC parse (success via HP
                        // scrape, duration span, is_cm/is_lcm from statechange 36, players) plus
                        // the dps.report permalink, so settle to Completed immediately and let
                        // control fall through to Step 4 (authoritative success/CM from the
                        // condensed response) and Step 7d/7e (boss icon + Dragon Council). The
                        // final save at the end of upload_file persists it with dragon data.
                        if record.is_convergence == Some(true) {
                            record.status = "Completed".to_string();
                            reset_consecutive_5xx();
                            crate::uploader::set_dps_report_down(false);
                            // No early save / no break: fall through so Step 7e populates the
                            // Dragon Council and the end-of-function save captures it all.
                        }
                        // ── Story: finalize locally, skip the Elite Insights wait ──
                        // Story steps have no boss or win/lose, and EI parses them slowly
                        // (returning a generic "DPS.Report"). We already have everything we
                        // need from the local EVTC — name ← map id, duration ← parse_duration,
                        // players ← parse_players — so mark the log Completed immediately and
                        // never park it in "Processing". Keep the dps.report permalink so the
                        // user can still open the finished report once EI completes server-side.
                        if record.is_story == Some(true) {
                            record.status = "Completed".to_string();
                            reset_consecutive_5xx();
                            crate::uploader::set_dps_report_down(false);
                            record.success = Some(true);
                            // Local duration (parse_duration) and player count (parse_players)
                            // were captured before upload — leave them as-is.
                            eprintln!("[UPLOAD_STATUS] emitting record: file={} is_cm={:?} is_lcm={:?} ura_regen={:?}", record.file_name, record.is_cm, record.is_lcm, record.ura_health_regen);
                            let _ = crate::config::add_to_history(&app, record.clone());
                            let _ = app.emit("upload-status", record.clone());
                            break;
                        }
                        // dps.report processes logs asynchronously: a freshly uploaded
                        // log returns `jsonAvailable: false` with `success:false`/`duration:0`
                        // because Elite Insights hasn't run yet. This is NOT a failure and
                        // NOT retryable — re-uploading just returns the same unprocessed
                        // stub forever (the stuck-"Uploading" bug). Treat it as a terminal
                        // "Processing" state: keep the url so the user can open it once EI
                        // finishes, leave success/duration unset.
                        let json_available = report
                            .encounter
                            .as_ref()
                            .and_then(|e| e.get("jsonAvailable"))
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true);
                        if !json_available && record.is_convergence != Some(true) {
                            record.status = "Processing".to_string();
                            record.success = None;
                            record.duration = None;
                            diag.determine_cause();
                            record.diagnostics = Some(diag.clone());
                            eprintln!("[UPLOAD_STATUS] emitting record: file={} is_cm={:?} is_lcm={:?} ura_regen={:?}", record.file_name, record.is_cm, record.is_lcm, record.ura_health_regen);
                            let _ = crate::config::add_to_history(&app, record.clone());
                            let _ = app.emit("upload-status", record.clone());
                            // Schedule a ONE-SHOT deferred re-check of this single URL.
                            // Elite Insights runs asynchronously on dps.report; once it
                            // finishes we flip the badge to Completed (no app restart needed).
                            if let Some(permalink) = record.url.clone() {
                                schedule_processing_check(
                                    app.clone(),
                                    client.clone(),
                                    record.file_name.clone(),
                                    permalink,
                                );
                            }
                            // Skip all further metadata enrichment — dps.report has the
                            // file and will process it; nothing more to do here.
                            break;
                        }

                        // ── Step 4: Parse encounter metadata from response ──────
                        eprintln!(
                            "[DPS_ENCOUNTER] Processing encounter for file={}",
                            record.file_name
                        );
                        if let Some(ref enc) = report.encounter {
                            eprintln!(
                                "[DPS_ENCOUNTER] enc keys: {}",
                                enc.as_object()
                                    .map(|o| o.keys().cloned().collect::<Vec<_>>().join(", "))
                                    .unwrap_or_default()
                            );
                            let api_boss = vstr(enc, "boss");
                            // Capture the local boss name + CM eligibility BEFORE the
                            // API boss name overwrites ours. dps.report can return a
                            // different name than what arcDPS recorded internally —
                            // e.g. "Vloxx" the NPC vs "Nexus of Eternity" the encounter.
                            // The CM-eligibility table is keyed on the local name, so we
                            // must snapshot it here to avoid false negatives in the fallback.
                            let pre_api_boss_name = record.boss_name.clone();
                            let pre_api_clean: String = pre_api_boss_name
                                .as_deref()
                                .unwrap_or("")
                                .to_lowercase()
                                .replace(|c: char| !c.is_ascii_alphanumeric(), "");
                            let pre_api_cm_eligible = record.is_convergence == Some(true)
                                || boss_cm_eligible(&pre_api_clean);
                            // dps.report returns "DPS.Report" for story instances (no real
                            // name); we already set the proper instance name from the map id
                            // above, so keep ours instead of clobbering it with the generic tag.
                            if api_boss.as_deref() != Some("DPS.Report") && api_boss.is_some() {
                                record.boss_name = api_boss;
                            }
                            // WvW: if dps.report names it World vs World, mark is_wvw + map_id
                            if let Some(ref name) = record.boss_name {
                                let l = name.to_lowercase();
                                if l.contains("world vs world") || l.contains("enemy players") {
                                    record.is_wvw = Some(true);
                                    if record.map_id.is_none() {
                                        record.map_id = local_wvw_map_id;
                                    }
                                    record.boss_name = Some("World vs World".to_string());
                                    record.boss_icon = Some("wvw".to_string());
                                }
                            }
                            // dps.report runs Elite Insights, which judges kill/wipe from
                            // the actual boss-death statechange — authoritative. The local
                            // HP scrape (last HP value seen) is weaker and only a fallback
                            // for when dps.report is unreachable. Always prefer EI's verdict.
                            // dps.report / Elite Insights is the authoritative source for
                            // kill-vs-wipe in the normal case. Convergences are the exception:
                            // dps.report does not run EI on them, so its `success`/`isCm`
                            // payload can be incomplete or misleading. Keep the local EVTC
                            // parse as the source of truth for convergence mode + kill status.
                            let api_success = vbool(enc, "success");
                            let local_kill = record
                                .boss_hp_left
                                .map(|hp| hp <= SUCCESS_HP_THRESHOLD)
                                .unwrap_or(false);
                            if record.is_convergence != Some(true) {
                                if let Some(v) = api_success {
                                    if v || local_kill {
                                        record.success = Some(true);
                                    } else {
                                        record.success = Some(false);
                                    }
                                } else if local_kill {
                                    record.success = Some(true);
                                }
                            }
                            // DURATION PRIORITY: local EI (accurate) > dps.report (accurate)
                            // > local EVTC span (rough). `record.duration` currently holds the
                            // rough local EVTC span (set at Parsing, e.g. 07:17) — useful as a
                            // placeholder but NOT the player-facing truth. If local EI already
                            // produced the accurate duration (e.g. 07:13), keep it. Otherwise
                            // prefer dps.report's `enc.duration` (the time dps.report itself
                            // shows) over the rough EVTC span, because dps.report's time is the
                            // real elapsed fight and matches what the user sees on dps.report.
                            // Only story logs keep the local span: dps.report reports 0 there
                            // before EI finishes, so overwriting with 0 would be wrong.
                            let api_duration = enc.get("duration").and_then(|v| v.as_f64());
                            if (!ei_duration_set || record.is_convergence == Some(true))
                                && record.is_story != Some(true)
                            {
                                if let Some(d) = api_duration {
                                    if d != 0.0 {
                                        record.duration = Some(d);
                                    }
                                }
                            }
                            record.num_players = enc
                                .get("numberOfPlayers")
                                .and_then(|v| v.as_u64())
                                .map(|n| n as u32);
                            let api_cm = vbool(enc, "isCm")
                                .or_else(|| enc.get("isCM").and_then(|v| v.as_bool()));
                            // Use the boss name / CM-eligibility captured BEFORE the API
                            // boss name overwrote ours. dps.report can return a different
                            // name than what arcDPS recorded (e.g. "Vloxx" vs
                            // "Nexus of Eternity"), and the CM-eligibility table is keyed
                            // on the local name — so using the post-overwrite name here
                            // would wrongly mark Vloxx CM as non-eligible and clobber the
                            // local health-threshold detection.
                            // EI enrichment (when it ran) is authoritative for CM/LCM —
                            // do not let the dps.report metadata path clobber it.
                            if record.ei_done != Some(true) {
                                if record.is_convergence == Some(true) {
                                    record.is_cm = Some(local_is_cm.unwrap_or(false));
                                } else if let Some(v) = api_cm {
                                    if v {
                                        record.is_cm = Some(true);
                                    } else {
                                        record.is_cm =
                                            Some(pre_api_cm_eligible && local_is_cm.unwrap_or(false));
                                    }
                                } else {
                                    record.is_cm =
                                        Some(pre_api_cm_eligible && local_is_cm.unwrap_or(false));
                                }

                                // LCM — only Ura (raid) and Temple of Febe (strike) are LCM-eligible.
                                // The dps.report API is authoritative for LCM (it returns
                                // "Legendary Challenge Mode" reliably). Prefer it; fall back to the
                                // local parse only when the API is unreachable (e.g. 503).
                                // NOTE: do NOT use `local_is_lcm.or(api_lcm)` — Option::or short-circuits,
                                // so a local `Some(false)` would discard a correct API `Some(true)`.
                                let api_lcm = enc
                                    .get("isLegendaryCm")
                                    .or_else(|| enc.get("isLegendary"))
                                    .or_else(|| enc.get("isLegendaryChallenge"))
                                    .or_else(|| enc.get("legendaryChallenge"))
                                    .and_then(|v| v.as_bool());
                                let lcm_eligible = record.is_convergence == Some(true)
                                    || boss_lcm_eligible(&pre_api_clean);
                                record.is_lcm = if record.is_convergence == Some(true) {
                                    local_is_lcm
                                } else if lcm_eligible {
                                    // If either source says LCM, use LCM (Ura: EI doesn't
                                    // expose isLegendaryCM, so local parse is authoritative).
                                    if api_lcm == Some(true) || local_is_lcm == Some(true) {
                                        Some(true)
                                    } else if api_lcm == Some(false) && local_is_lcm == Some(false) {
                                        Some(false)
                                    } else {
                                        // One is None, use whichever is Some
                                        api_lcm.or(local_is_lcm)
                                    }
                                } else {
                                    Some(false)
                                };
                            }

                            // Quick Play: fall back to dps.report's instance-buff list
                            // only when the local EVTC buff-scan and EI enrich both came
                            // up short (None). The local scan is authoritative for
                            // QP-eligible bosses; the dps.report getJson response includes
                            // `presentInstanceBuffs` (an array of [buffId, stacks, phaseIdx])
                            // which lists the QP buffs (77676, 79492) when they were present.
                            // Only set for QP-eligible bosses so we never accidentally tag a
                            // non-QP raid as Quick Play.
                            if record.is_quick_play.is_none() && quick_play_boss(&pre_api_clean) {
                                if let Some(buffs) =
                                    enc.get("presentInstanceBuffs").and_then(|v| v.as_array())
                                {
                                    for entry in buffs {
                                        if let Some(arr) = entry.as_array() {
                                            if let Some(id) = arr.first().and_then(|v| v.as_u64()) {
                                                if crate::ei_ids::QUICK_PLAY_BUFF_IDS.contains(&(id as u32)) {
                                                    record.is_quick_play = Some(true);
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            // Ura CM/LCM: detect health regeneration phase (AHR = After Health Regeneration).
                            // Check local EI cache first (has phases), then fall back to local EVTC parse
                            let is_ura = record.boss_name.as_deref().map_or(false, |name| {
                                let n = name.to_lowercase();
                                n.contains("ura")
                                    && (n.contains("steamshrieker")
                                        || n == "ura"
                                        || n.contains("godscream"))
                            });
                            if is_ura && (record.is_cm == Some(true) || record.is_lcm == Some(true))
                            {
                                // Try to get phases from local EI cache
                                if let Some(ei_url) = &record.url {
                                    if let Some(ei) =
                                        crate::ei_runner::cached_ei_report(&app, ei_url)
                                    {
                                        let ei_phases: Vec<String> = ei
                                            .get("phases")
                                            .and_then(|v| v.as_array())
                                            .map(|phases| {
                                                phases
                                                    .iter()
                                                    .filter_map(|p| {
                                                        p.get("name")
                                                            .and_then(|n| n.as_str())
                                                            .map(|s| s.to_string())
                                                    })
                                                    .collect()
                                            })
                                            .unwrap_or_default();

                                        eprintln!(
                                            "[AHR_DEBUG] dps.report path: boss={:?} ei_phases={:?}",
                                            record.boss_name, ei_phases
                                        );

                                        let has_healed_phase = ei_phases.iter().any(|name| {
                                            name == "100% - 1%"
                                                || name.contains("100% - 1%")
                                                || name == "Healed"
                                                || name.to_lowercase().contains("healed")
                                                || name.contains("100%") && name.contains("1%")
                                        });
                                        eprintln!(
                                            "[AHR_DEBUG] has_healed_phase={}",
                                            has_healed_phase
                                        );
                                        if has_healed_phase {
                                            record.ura_health_regen = Some("AHR".to_string());
                                            eprintln!(
                                                "[AHR_DEBUG] ✓ Set AHR badge from dps.report path"
                                            );
                                        }
                                    }
                                }
                            }

                            // Auto-award a VL rank for a successful CM/LCM kill, if the
                            // encounter defines one. Adds to the rank set without
                            // clearing any manually-selected ranks; only sets when absent.
                            let boss_key = record
                                .boss_name
                                .as_deref()
                                .unwrap_or("")
                                .to_lowercase()
                                .replace(|c: char| !c.is_ascii_alphanumeric(), "");
                            if let Some(auto_id) = crate::vl_ranks::auto_rank_for(
                                &boss_key,
                                record.is_cm,
                                record.is_lcm,
                                record.is_convergence == Some(true),
                                record.success,
                            ) {
                                let set = record.vl_rank.get_or_insert_with(Vec::new);
                                if !set.iter().any(|r| r == &auto_id) {
                                    set.push(auto_id);
                                }
                            }

                            // Auto-award the Petrified mechanic rank for Cerus CM/LCM
                            // logs that reached the 50% split with <=10 Empowered stacks
                            // (proven by a Some stack count). Fires on kills AND wipes
                            // (no success requirement); adds only when absent so a
                            // manual removal is respected.
                            if crate::vl_ranks::auto_petrified_for(
                                &boss_key,
                                record.is_cm,
                                record.is_lcm,
                                record.is_convergence == Some(true),
                                record.cerus_empowered_stacks,
                            ) {
                                let set = record.vl_rank.get_or_insert_with(Vec::new);
                                if !set.iter().any(|r| r == "petrified") {
                                    set.push("petrified".to_string());
                                }
                            }

                            // Keep an HP-left figure only when the log is a genuine wipe
                            // (Success=false). For kills we clear it so the UI doesn't show a
                            // misleading "0.00% HP left" next to a green Success check.
                            // IMPORTANT: the Parsing stage already ran local EI and wrote the
                            // *correct* per-form HP-left into `record.boss_hp_left` (e.g. a
                            // multi-form Conjured Amalgamated wipe reports the engaged form's
                            // HP, not the un-reached 100%). Prefer that EI value on a wipe;
                            // only fall back to the raw EVTC scrape (`boss_hp_left_local`,
                            // which is 100 for multi-form wipes) when EI produced nothing.
                            // Wiping `record.boss_hp_left` with `boss_hp_left_local` here was
                            // the root cause of the resolved card showing 100% while the
                            // stepper (still showing the pre-Step-4 EI value) showed correctly.
                            record.boss_hp_left = if record.success == Some(false) {
                                if record.boss_hp_left.is_some() {
                                    record.boss_hp_left.take()
                                } else {
                                    boss_hp_left_local
                                }
                            } else {
                                None
                            };

                            // ── Step 5: Merge role info from API into local player list ──
                            let api_roles = extract_api_roles(enc);
                            if !local_players.is_empty() {
                                record.players =
                                    Some(merge_roles(local_players.clone(), &api_roles));
                            } else if !api_roles.is_empty() {
                                record.players = Some(api_roles);
                                record.num_players =
                                    record.players.as_ref().map(|p| p.len() as u32);
                            }
                        }

                        // ── Step 6: Fallback metadata fetch if players still missing ──
                        if record.players.as_ref().is_none_or(|p| p.is_empty()) {
                            if let Some(meta_players) =
                                fetch_metadata_players(&client, &report.id).await
                            {
                                record.players = Some(meta_players);
                                record.num_players =
                                    record.players.as_ref().map(|p| p.len() as u32);
                            }
                        }

                        // ── Step 7: Fetch boss-phase duration for Convergence CM logs ──
                        if record.is_convergence == Some(true) && record.is_cm == Some(true) {
                            if let Some(ref permalink) = record.url {
                                if let Some(boss_secs) = fetch_boss_duration(
                                    &client,
                                    permalink,
                                    record.duration.unwrap_or(0.0),
                                )
                                .await
                                {
                                    record.boss_duration = Some(boss_secs);
                                }
                            }
                        }

                        // ── Step 7b: local boss-fight duration fallback ──
                        // dps.report EI JSON can be unavailable/403/HTML for Convergences.
                        // EI itself shows both times anyway, so if Step 7 didn't populate
                        // boss_duration, derive it locally from arcdps StateChange::HealthUpdate
                        // on the boss agent. Light, offline, no extra dependency.
                        if record.boss_duration.is_none() {
                            if let Some(boss_secs) =
                                crate::evtc_parser::parse_boss_fight_duration(&file_bytes)
                            {
                                record.boss_duration = Some(boss_secs);
                            }
                        }

                        // ── Step 7c: Group DPS badge for Kitty Golem (Special Forces Training Area) ──
                        // Only fetch for golem logs for now (per user scope). Reuses the same dps.report
                        // getJson we already hit, so no extra endpoint call when the log is a golem.
                        if is_kitty_golem(&record.boss_name) {
                            if let Some(ref permalink) = record.url {
                                if let Some(dps) = fetch_group_dps(&client, permalink).await {
                                    record.group_dps = Some(dps);
                                }
                            }
                        }

                        // ── Step 7d: Boss portrait (thumbnail) + instance name from full getJson ──
                        // The condensed upload response carries neither `fightIcon` nor
                        // `fightName`, so fetch them here. One call, both fields. The
                        // instance name (e.g. "Harvest Temple CM") is what lets the frontend
                        // classify Janthir convergences under "Mount Balrior" instead of
                        // "Other Strikes".
                        if record.boss_icon.is_none() || record.instance_name.is_none() {
                            if let Some(ref permalink) = record.url {
                                let (icon, name) = fetch_boss_meta(&client, permalink).await;
                                if icon.is_some() {
                                    record.boss_icon = icon;
                                }
                                if name.is_some() {
                                    record.instance_name = name;
                                }
                            }
                        }

                        // ── Step 7e: Harvest Temple "Dragon Council" per-dragon HP + timeline ──
                        // Source of truth is dps.report's `phases[]` (the EVTC has no
                        // per-dragon HP). Persist so the card renders offline-safe.
                        // Only valid for The Dragonvoid — other bosses (e.g. Whisper/
                        // Fraenir of Jormag) also carry "jormag" phases and would get
                        // a spurious Dragon Council strip.
                        let rec_boss_l = record
                            .boss_name
                            .as_deref()
                            .unwrap_or("")
                            .to_lowercase()
                            .replace(|c: char| !c.is_ascii_alphanumeric(), "");
                        let is_dv = is_dragonvoid_boss(&rec_boss_l);
                        if is_dv && record.bosses_hp.is_none() {
                            if let Some(ref permalink) = record.url {
                                if let Some(dragons) = fetch_dragon_phases(&client, permalink).await
                                {
                                    record.bosses_hp = Some(dragons);
                                }
                            }
                        }
                        if is_dv && record.bosses_phases.is_none() {
                            // Only fetch the dragon timeline when we know the success
                            // state. `record.success` can be None at upload-response
                            // time for HT (the local parser deliberately withholds
                            // clear/fail verdict, see evtc_parser.rs:363-371). Using
                            // `unwrap_or(false)` would build a wipe timeline that the
                            // getJson poll can never correct (because bosses_phases
                            // is already set). Let the getJson poll handle it instead.
                            if let Some(success) = record.success {
                                if let Some(ref permalink) = record.url {
                                    if let Some(phases) =
                                        fetch_dragon_timeline(&client, permalink, success).await
                                    {
                                        record.bosses_phases = Some(phases);
                                    }
                                }
                            }
                        }
                        if record.bosses_hp.is_some() || record.bosses_phases.is_some() {
                            record.local_fallback = false;
                            record.dragonvoid_add_evidence = None;
                        }

                        // Discord — post to every enabled webhook whose filters match (Phase 0 + 2A).
                        if !config.discord_webhooks.is_empty() {
                            let mut any_pending = false;
                            for wh in &config.discord_webhooks {
                                if !wh.enabled || wh.url.trim().is_empty() {
                                    log_webhook_attempt(
                                        &app,
                                        wh,
                                        &record,
                                        false,
                                        "disabled or empty url",
                                        None,
                                    );
                                    continue;
                                }
                                if !webhook_matches(&wh.filters, &record) {
                                    log_webhook_attempt(
                                        &app,
                                        wh,
                                        &record,
                                        false,
                                        "filter did not match",
                                        None,
                                    );
                                    continue;
                                }
                                let delivered = send_discord_with_retry(
                                    &client,
                                    &wh.url,
                                    &record,
                                    build_mention_str(&wh.mention_roles, &wh.mention).as_deref(),
                                    wh.thread_id.as_deref(),
                                )
                                .await;
                                log_webhook_attempt(
                                    &app,
                                    wh,
                                    &record,
                                    true,
                                    if delivered {
                                        "delivered"
                                    } else {
                                        "delivery failed"
                                    },
                                    Some(delivered),
                                );
                                if !delivered {
                                    any_pending = true;
                                }
                            }
                            record.discord_pending = Some(any_pending);
                        }

                        break; // Success! Break retry loop
                    }
                    Err(e) => {
                        diag.determine_cause();
                        record.status = "Failed".to_string();
                        record.error_msg = Some(format!(
                            "Failed to parse dps.report response: {} — Likely cause: {}",
                            e, diag.likely_cause
                        ));
                        should_retry = true;
                        retry_reason = format!("JSON parse error: {}", e);
                    }
                }
            }
            Ok(resp) => {
                let code = resp.status();
                let body = resp.text().await.unwrap_or_default();
                diag.upload_response_status = Some(code.as_u16());
                diag.upload_response_body = Some(body.clone());
                diag.determine_cause();

                if code.as_u16() == 422
                    && (body.to_lowercase().contains("identical")
                        || body.to_lowercase().contains("already uploaded"))
                {
                    record.status = "Duplicate".to_string();
                    record.error_msg = Some("Duplicate upload: This file was recently uploaded and is still being processed on the server.".to_string());
                    // dps.report returns 422 ("already uploaded") when the file was uploaded
                    // before (by you or a friend). It ALSO returns the permalink of that existing
                    // report in the same response body — so the log already exists on dps.report.
                    // Resolve it (fetch EI verdict + duration) instead of retrying: re-posting the
                    // same bytes just returns the same 422 forever (the stuck-"Uploading" bug).
                    let dup_permalink =
                        if let Ok(res_json) = serde_json::from_str::<serde_json::Value>(&body) {
                            res_json
                                .get("permalink")
                                .and_then(|p| p.as_str())
                                .map(|s| s.to_string())
                        } else {
                            None
                        };
                    if let Some(permalink) = dup_permalink {
                        record.url = Some(permalink.clone());
                        let _ = crate::config::add_to_history(&app, record.clone());
                        // Personal Story / non-EI instances (story maps) are NOT parsed by
                        // Elite Insights — dps.report never produces a `success`/`duration`
                        // verdict for them, so there is nothing to poll for. The permalink IS
                        // the only thing we need: settle to Completed immediately. (This is
                        // the common Wingman + Portal Protocol double-upload scenario, where
                        // Wingman posts first and we get the 422 with the existing link.)
                        let is_story = record.is_story == Some(true)
                            || record.map_id.map(is_story_map_id).unwrap_or(false);
                        if is_story {
                            record.status = "Completed".to_string();
                            reset_consecutive_5xx();
                            crate::uploader::set_dps_report_down(false);
                            record.success = Some(true);
                            // Keep local duration/players; story has no EI combat verdict.
                            let _ = crate::config::add_to_history(&app, record.clone());
                            eprintln!("[UPLOAD_STATUS] emitting record: file={} is_cm={:?} is_lcm={:?} ura_regen={:?}", record.file_name, record.is_cm, record.is_lcm, record.ura_health_regen);
                            let _ = app.emit("upload-status", record.clone());
                        } else {
                            // Convergence CM: dps.report does not run Elite Insights on
                            // these logs, so there is no `success`/duration to wait for.
                            // Use the local EVTC parse and mark the duplicate as Completed
                            // immediately instead of polling `getJson` forever.
                            let is_conv_cm =
                                record.is_convergence == Some(true) && record.is_cm == Some(true);
                            if is_conv_cm {
                                record.status = "Completed".to_string();
                                reset_consecutive_5xx();
                                crate::uploader::set_dps_report_down(false);
                                if record.success.is_none() {
                                    record.success = Some(
                                        record
                                            .boss_hp_left
                                            .map(|hp| hp <= SUCCESS_HP_THRESHOLD)
                                            .unwrap_or(false),
                                    );
                                }
                                let _ = crate::config::add_to_history(&app, record.clone());
                                eprintln!("[UPLOAD_STATUS] emitting record: file={} is_cm={:?} is_lcm={:?} ura_regen={:?}", record.file_name, record.is_cm, record.is_lcm, record.ura_health_regen);
                                let _ = app.emit("upload-status", record.clone());
                            } else {
                                // EI-parsed encounter (raid/strike/fractal): schedule the deferred
                                // poll that flips Processing→Completed once EI finishes server-side.
                                schedule_processing_check(
                                    app.clone(),
                                    client.clone(),
                                    record.file_name.clone(),
                                    permalink,
                                );
                            }
                        }
                        should_retry = false;
                    } else {
                        // Duplicate but no permalink returned yet (still processing).
                        // Enable retry so we poll the upload again after a backoff.
                        should_retry = true;
                        retry_reason =
                            "Duplicate (still processing on server, retrying)".to_string();
                    }
                } else if code == 429 {
                    // Rate limited (25 req/60s on /uploadContent). Park as On Hold
                    // with a clear message instead of marking Failed; the safety net
                    // retries after the backoff. Do NOT count against the offline flag.
                    record.status = "On Hold".to_string();
                    record.error_msg = Some(format!(
                        "dps.report rate limit (HTTP 429) — retrying in 60s. {}",
                        diag.likely_cause
                    ));
                    queue_webhooks_for_recovery(&app, &config, &record);
                } else if code.is_server_error() {
                    // A dps.report 5xx (502/503/500/504) is a SERVER OUTAGE, not a bad
                    // file. Park the log as "On Hold" (amber, not red Error) so the card
                    // stops screaming and keeps showing the locally-parsed HP%/time/date.
                    // should_retry stays true so the exponential backoff (3/6/12/60s)
                    // self-heals and auto-flips to Completed once dps.report recovers — no
                    // user action needed. Only the *terminal* badge changes; the file is fine.
                    record.status = "On Hold".to_string();
                    record.error_msg = Some(format!(
                        "dps.report is down (HTTP {}) — upload paused, will retry automatically. {}",
                        code, diag.likely_cause
                    ));
                    // Treat repeated 5xx as a real outage even if the lightweight
                    // health check still reports "online" (false positive). After 2
                    // consecutive 5xx responses, flip the offline flag so the UI
                    // and the queue react correctly.
                    let n = incr_consecutive_5xx();
                    if n >= 2 {
                        crate::uploader::set_dps_report_down(true);
                    }
                    // Queue matching webhooks...
                    // webhook dispatch only runs on success, so an On-Hold log never posts.
                    // When dps.report recovers we drain and re-fire instead of losing the post.
                    queue_webhooks_for_recovery(&app, &config, &record);
                } else {
                    record.status = "Failed".to_string();
                    record.error_msg = Some(format!(
                        "dps.report HTTP {} — {} — Likely cause: {}",
                        code, body, diag.likely_cause
                    ));
                }

                // Retry ONLY on genuinely transient faults — a dps.report 5xx outage or a
                // network blip. A 422 "already uploaded" is NOT transient (it resolves via
                // the Duplicate path above, never by re-posting), so it must stay non-retryable.
                if code.is_server_error() {
                    should_retry = true;
                    retry_reason = format!("HTTP {}", code);
                }
            }
            Err(e) => {
                diag.upload_response_status = None;
                diag.upload_response_body = Some(format!("Network error: {}", e));
                diag.determine_cause();

                let is_offline = e.is_connect()
                    || e.is_timeout()
                    || e.to_string().contains("dns")
                    || e.to_string().contains("10065")
                    || e.to_string().contains("10051");
                if is_offline {
                    record.status = "On Hold".to_string();
                    record.error_msg = Some(
                        "Offline — Upload on hold waiting for internet connection".to_string(),
                    );
                    should_retry = false;
                    // Same as the 5xx path: queue matching webhooks for re-send when back online.
                    queue_webhooks_for_recovery(&app, &config, &record);
                } else {
                    record.status = "Failed".to_string();
                    record.error_msg = Some(format!(
                        "Network error: {} — Likely cause: {}",
                        e, diag.likely_cause
                    ));
                    should_retry = true;
                }
                retry_reason = format!("Network error: {}", e);
            }
        }

        if should_retry && attempt < max_attempts {
            // Exponential backoff: 3s, 6s, 12s… capped at 60s, so a
            // dps.report outage self-heals without hammering the server.
            let base: u64 = 3;
            let factor = 2u64.saturating_pow(attempt.saturating_sub(1));
            let secs = (base * factor).min(60);
            eprintln!(
                "[uploader] Upload failed ({}), retrying in {}s (attempt {}/{})",
                retry_reason,
                secs,
                attempt + 1,
                max_attempts
            );
            tokio::time::sleep(Duration::from_secs(secs)).await;
        } else {
            break; // Max attempts reached or non-retryable error
        }
    }

    // If dps.report enrichment never landed, backfill the card from the local
    // EVTC so we still show boss name, success, duration, mode, players.
    if matches!(record.status.as_str(), "Failed" | "On Hold") {
        apply_local_fallback(&mut record, &file_bytes);
    }
    // Final diagnostics emission
    diag.determine_cause();
    record.diagnostics = Some(diag.clone());
    if record.status == "Completed" || record.status == "Failed" {
        let _ = crate::config::add_to_history(&app, record.clone());
    }
    let _ = app.emit("upload-status", record.clone());
    let _ = app.emit("upload-diagnostics", diag);

    // Defer Wingman import until a terminal state, and only when Wingman is enabled.
        if !config.wingman_enabled {
            return outcome_from_status(&record.status);
        }
        let is_terminal = matches!(record.status.as_str(), "Completed" | "Failed" | "On Hold");
        if !is_terminal {
            return outcome_from_status(&record.status);
        }
        // Convergences and Story logs (and WvW) are not valid Wingman logs.
        let skip_wingman = record.is_convergence == Some(true)
            || record.is_story == Some(true)
            || record.is_wvw == Some(true);
        if skip_wingman {
            return outcome_from_status(&record.status);
        }
    if let Some(ref permalink) = record.url {
        let permalink = permalink.clone();
        let mut rec = record.clone();
        let app_clone = app.clone();
        tauri::async_runtime::spawn(async move {
            // If we already imported this permalink, do not hammer Wingman again.
            let history = crate::config::load_history(&app_clone);
            if history.iter().any(|r| {
                r.url.as_deref() == Some(permalink.as_str())
                    && (r.wingman_status.as_deref() == Some("imported")
                        || r.wingman_status.as_deref() == Some("in_progress")
                        || r.wingman_status.as_deref() == Some("queued"))
            }) {
                return;
            }
            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
                .build()
                .unwrap_or_else(|_| reqwest::Client::new());
            let url = format!(
                "https://gw2wingman.nevermindcreations.de/api/importLogQueued?link={}",
                permalink
            );
            // Pre-check against Wingman's own queue/DB state so we don't
            // re-import (or mis-label) a log that is already known there.
            let mut known_outcome: Option<&str> = None;
            let precheck_url = format!(
                "https://gw2wingman.nevermindcreations.de/api/checkLogQueuedOrDB?link={}",
                permalink
            );
            if let Ok(resp) = client.get(&precheck_url).send().await {
                if let Ok(text) = resp.text().await {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                        if v.get("inDB").and_then(|b| b.as_bool()) == Some(true) {
                            known_outcome = Some("imported");
                        } else if v.get("inQueue").and_then(|b| b.as_bool()) == Some(true) {
                            known_outcome = Some("queued");
                        }
                    }
                }
            }

            let outcome: String = if let Some(o) = known_outcome {
                o.to_string()
            } else {
                match client.get(&url).send().await {
                    Ok(resp) => {
                        let status = resp.status();
                        let text = resp.text().await.unwrap_or_default();
                        eprintln!(
                            "[uploader] Wingman import status for {}: {}, body: {}",
                            permalink, status, text
                        );
                        if status.is_success() {
                            // Wingman may return HTTP 200 with a body indicating the log
                            // was already present (`success:0` / `already in wingman DB`).
                            // Treat that as terminal imported-equivalent, not failed, so
                            // we don't keep retrying an already-known log.
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                                let success = v.get("success").and_then(|s| s.as_i64());
                                let note = v
                                    .get("note")
                                    .and_then(|s| s.as_str())
                                    .unwrap_or("")
                                    .to_lowercase();
                                if success == Some(1) {
                                    "queued".to_string()
                                } else if success == Some(0)
                                    || note.contains("already")
                                    || note.contains("in wingman")
                                {
                                    "imported".to_string()
                                } else {
                                    "failed".to_string()
                                }
                            } else {
                                let lower = text.to_lowercase();
                                if lower.contains("success:0")
                                    || lower.contains("already in wingman db")
                                    || lower.contains("already in wingmandb")
                                {
                                    "imported".to_string()
                                } else {
                                    "queued".to_string()
                                }
                            }
                        } else {
                            "failed".to_string()
                        }
                    }
                    Err(e) => {
                        eprintln!("[uploader] Wingman import error for {}: {}", permalink, e);
                        "failed".to_string()
                    }
                }
            };
            rec.wingman_status = Some(outcome.to_string());
            let rec_for_event = rec.clone();
            let _ = crate::config::add_to_history(&app_clone, rec);
            let _ = app_clone.emit("upload-status", rec_for_event);
        });
    }

    // Raw-log Wingman fallback when dps.report is down / no permalink.
    if record.url.is_none() && config.wingman_enabled {
        let skip_wingman = record.is_convergence == Some(true)
            || record.is_story == Some(true)
            || record.is_wvw == Some(true);
        if !skip_wingman && matches!(record.status.as_str(), "On Hold" | "Failed" | "Completed") {
            let fp = record.file_path.clone();
            let app_clone = app.clone();
            let already = crate::config::load_history(&app).iter().any(|r| {
                            r.file_path == fp
                                && (r.wingman_status.as_deref() == Some("imported")
                                    || r.wingman_status.as_deref() == Some("in_progress")
                                    || r.wingman_status.as_deref() == Some("queued"))
                        });
                        if !already {
                            tauri::async_runtime::spawn(async move {
                                let _ = crate::wingman_raw_upload(app_clone, fp).await;
                            });
                        }
                    }
                }

                let outcome = match record.status.as_str() {
                    "Completed" | "Duplicate" => UploadOutcome::Completed,
                    "Processing" => UploadOutcome::Processing,
                    "On Hold" => UploadOutcome::OnHold,
                    _ => UploadOutcome::Failed,
                };
                outcome
            }

// ─── Local EVTC parsing ───────────────────────────────────────────────────────

/// Parse the binary log file and convert to PlayerInfo with empty roles.

// ─── API role extraction ──────────────────────────────────────────────────────

/// Helper to extract numeric DPS from float, int, array of floats/objects, or nested object.
fn extract_dps_number(val: Option<&Value>) -> Option<f64> {
    let v = val?;
    if let Some(n) = v.as_f64() {
        return Some(n);
    }
    if let Some(arr) = v.as_array() {
        if let Some(first) = arr.first() {
            if let Some(n) = first.as_f64() {
                return Some(n);
            }
            if let Some(n) = first.get("dps").and_then(|x| x.as_f64()) {
                return Some(n);
            }
        }
    }
    if let Some(n) = v.get("dps").and_then(|x| x.as_f64()) {
        return Some(n);
    }
    None
}

/// Try to pull player roles out of the encounter Value returned by dps.report.
/// Returns a Vec keyed by account name with role, dps, and cleave_dps set.
fn extract_api_roles(enc: &Value) -> Vec<PlayerInfo> {
    let players_val = match enc.get("players") {
        Some(v) => v,
        None => return vec![],
    };

    // WvW: detect by presence of an "Enemy Players" target.
    let is_wvw = enc
        .get("targets")
        .and_then(|t| t.as_array())
        .map(|arr| {
            arr.iter()
                .any(|tgt| tgt.get("name").and_then(|n| n.as_str()) == Some("Enemy Players"))
        })
        .unwrap_or(false);

    let raws: Vec<&Value> = if let Some(arr) = players_val.as_array() {
        arr.iter().collect()
    } else if let Some(obj) = players_val.as_object() {
        obj.values().collect()
    } else {
        return vec![];
    };

    raws.iter()
        .filter_map(|p| {
            // 1. Cleave DPS from dpsAll
            let cleave = extract_dps_number(p.get("dpsAll"));

            // 2. Target DPS from dpsTargets (first target), falling back to cleave DPS
            let target_val = p.get("dpsTargets").and_then(|t| {
                if let Some(arr) = t.as_array() {
                    if let Some(first) = arr.first() {
                        if let Some(sub_arr) = first.as_array() {
                            sub_arr.first()
                        } else {
                            Some(first)
                        }
                    } else {
                        None
                    }
                } else if let Some(obj) = t.as_object() {
                    obj.get("0").and_then(|v2| {
                        if let Some(arr2) = v2.as_array() {
                            arr2.first()
                        } else {
                            Some(v2)
                        }
                    })
                } else {
                    None
                }
            });

            let dps = if is_wvw {
                cleave
            } else {
                extract_dps_number(target_val).or(cleave)
            };

            Some(PlayerInfo {
                display_name: vstr_val(p, "displayName")
                    .or_else(|| vstr_val(p, "name"))
                    .unwrap_or_default(),
                account: vstr_val(p, "account")
                    .or_else(|| vstr_val(p, "username"))
                    .unwrap_or_default(),
                profession: p.get("profession").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                elite_spec: p.get("eliteSpec").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                subgroup: p
                    .get("group")
                    .or_else(|| p.get("subgroup"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1) as u32,
                role: vstr_val(p, "role").unwrap_or_default(),
                dps,
                cleave_dps: cleave,
            })
        })
        .collect()
}

/// Merge API-provided roles into locally-parsed players (matched by account name or display name).
/// Map a Guild Wars 2 profession name (as Elite Insights emits it, e.g.
/// "Harbinger", "Evoker") to its stable numeric id. Unknown/empty -> 0.
pub fn profession_id(name: &str) -> u32 {
    match name.trim().to_ascii_lowercase().as_str() {
        "guardian" => 1,
        "warrior" => 2,
        "engineer" => 3,
        "ranger" => 4,
        "thief" => 5,
        "elementalist" => 6,
        "mesmer" => 7,
        "necromancer" => 8,
        "revenant" => 9,
        // Common elite-spec names EI may emit in place of the base profession.
        "dragonhunter" | "firebrand" | "willbender" => 1,
        "berserker" | "spellbreaker" | "bladesworn" => 2,
        "scrapper" | "holosmith" => 3,
        "druid" | "soulbeast" | "untamed" => 4,
        "daredevil" | "deadeye" | "specter" => 5,
        "tempest" | "weaver" | "catalyst" => 6,
        "chronomancer" | "mirage" | "virtuoso" => 7,
        "reaper" | "scourge" | "harbinger" => 8,
        "herald" | "renegade" | "vindicator" => 9,
        "evoker" => 4, // EI's Untamed alias edge-case; safe fallback
        _ => 0,
    }
}

fn merge_roles(mut local: Vec<PlayerInfo>, api: &[PlayerInfo]) -> Vec<PlayerInfo> {
    for lp in &mut local {
        let clean_lp_account = lp.account.trim_start_matches(':');
        if let Some(ap) = api.iter().find(|a| {
            let clean_ap_account = a.account.trim_start_matches(':');
            clean_ap_account.eq_ignore_ascii_case(clean_lp_account)
                || (!a.display_name.is_empty()
                    && a.display_name.eq_ignore_ascii_case(&lp.display_name))
        }) {
            if !ap.role.is_empty() {
                lp.role = ap.role.clone();
            }
            if ap.dps.is_some() {
                lp.dps = ap.dps;
            }
            if ap.cleave_dps.is_some() {
                lp.cleave_dps = ap.cleave_dps;
            }
        }
    }
    local
}

// ─── Metadata fallback ────────────────────────────────────────────────────────

async fn fetch_metadata_players(client: &reqwest::Client, id: &str) -> Option<Vec<PlayerInfo>> {
    let url = format!(
        "https://dps.report/getUploadMetadata?ids={}&anonymous=false",
        id
    );
    let resp = client
        .get(&url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .ok()?;
    let json: Value = resp.json().await.ok()?;
    let meta = json.get(id)?;
    let arr = meta.get("players")?.as_array()?;

    if arr.is_empty() {
        return None;
    }

    let mut players: Vec<PlayerInfo> = arr
        .iter()
        .filter_map(|p| {
            let cleave = extract_dps_number(p.get("dpsAll"));
            let target_val = p.get("dpsTargets").and_then(|t| {
                if let Some(arr) = t.as_array() {
                    if let Some(first) = arr.first() {
                        if let Some(sub_arr) = first.as_array() {
                            sub_arr.first()
                        } else {
                            Some(first)
                        }
                    } else {
                        None
                    }
                } else if let Some(obj) = t.as_object() {
                    obj.get("0").and_then(|v2| {
                        if let Some(arr2) = v2.as_array() {
                            arr2.first()
                        } else {
                            Some(v2)
                        }
                    })
                } else {
                    None
                }
            });
            let dps = extract_dps_number(target_val).or(cleave);

            Some(PlayerInfo {
                display_name: vstr_val(p, "displayName")
                    .or_else(|| vstr_val(p, "name"))
                    .unwrap_or_default(),
                account: vstr_val(p, "username")
                    .or_else(|| vstr_val(p, "account"))
                    .unwrap_or_default(),
                profession: p.get("profession")?.as_u64()? as u32,
                elite_spec: p.get("eliteSpec").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                subgroup: p.get("subgroup").and_then(|v| v.as_u64()).unwrap_or(1) as u32,
                role: vstr_val(p, "role").unwrap_or_default(),
                dps,
                cleave_dps: cleave,
            })
        })
        .collect();

    players.sort_by(|a, b| {
        a.subgroup
            .cmp(&b.subgroup)
            .then(a.display_name.cmp(&b.display_name))
    });
    Some(players)
}

// ─── Boss-phase duration fetch (Convergence CM only) ─────────────────────────

/// Calls the dps.report getJson endpoint and extracts the boss-phase duration
/// from Elite Insights' phases array.
///
/// EI phase naming/layout varies by encounter and EI version, so we don't rely on
/// fragile name matching. Instead we use the one signal we always have — the total
/// encounter duration (`total_seconds`, from `record.duration`):
///   • The "full encounter" phase is the one whose duration ≈ total (or whose name
///     contains "full"). We exclude it.
///   • The boss-phase window is the longest *remaining* phase.
/// Returns duration in **seconds** or None if unavailable.
async fn fetch_boss_duration(
    client: &reqwest::Client,
    permalink: &str,
    total_seconds: f64,
) -> Option<f64> {
    let url = format!("https://dps.report/getJson?permalink={}", permalink);
    let resp = client
        .get(&url)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .ok()?;

    let status = resp.status();
    if !status.is_success() {
        return None;
    }

    let resp_text = resp.text().await.ok()?;
    let json: Value = match serde_json::from_str(&resp_text) {
        Ok(v) => v,
        Err(_) => return None,
    };

    // EI JSON top-level: { phases: [ { name, duration, ... }, ... ] }
    let phases = match json.get("phases").and_then(|v| v.as_array()) {
        Some(a) => a,
        None => return None,
    };

    let total_ms = total_seconds * 1000.0;
    let mut best_ms: f64 = 0.0;

    for phase in phases.iter() {
        let name = phase
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        let dur_ms = phase
            .get("duration")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);

        // Skip the full-encounter phase: matches by name OR by duration ≈ total.
        let is_full = name.contains("full")
            || (total_ms > 0.0 && (dur_ms - total_ms).abs() < total_ms * 0.05);
        if is_full {
            continue;
        }

        if dur_ms > best_ms {
            best_ms = dur_ms;
        }
    }

    if best_ms > 0.0 {
        Some(best_ms / 1000.0)
    } else {
        None
    }
}

/// True if the log's boss is a Kitty Golem (Special Forces Training Area dummy).
/// dps.report reports the golem as "Standard Kitty Golem" / "Kitty Golem" / "golem".
fn is_kitty_golem(boss_name: &Option<String>) -> bool {
    let b = boss_name
        .as_deref()
        .unwrap_or("")
        .to_lowercase()
        .replace(|c: char| !c.is_ascii_alphanumeric(), "");
    b.contains("kittygolem") || b == "golem"
}

/// Calls dps.report getJson and extracts the **group DPS** — the sum of every
/// player's all-targets DPS (players[].dpsAll[0].dps). This is the total damage
/// output of the squad for the fight, the number the frontend shows as the DMG
/// badge. Returns None if dps.report is unreachable or the JSON lacks the field.
async fn fetch_group_dps(client: &reqwest::Client, permalink: &str) -> Option<f64> {
    let url = format!("https://dps.report/getJson?permalink={}", permalink);
    let resp = client
        .get(&url)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json: Value = resp.json().await.ok()?;
    let players = json.get("players")?.as_array()?;
    let mut total: f64 = 0.0;
    let mut any = false;
    for p in players {
        // dpsAll is a per-target array; index 0 is the all-targets aggregate.
        let dps_all = p.get("dpsAll").and_then(|v| v.as_array())?;
        if let Some(first) = dps_all.first() {
            if let Some(dps) = first.get("dps").and_then(|v| v.as_f64()) {
                total += dps;
                any = true;
            }
        }
    }
    if any {
        Some(total)
    } else {
        None
    }
}

/// Apply best-effort local EVTC metadata when dps.report enrichment failed.
/// This leaves the record in a usable degraded state instead of a half-empty one.
fn apply_local_fallback(record: &mut UploadRecord, bytes: &[u8]) {
    let meta = crate::evtc_parser::parse_local_fallback(bytes);
    if let Some(m) = meta {
        if record.boss_name.is_none() {
            record.boss_name = m.boss_name;
        }
        if record.success.is_none() {
            record.success = m.success;
        }
        if record.duration.is_none() {
            record.duration = m.duration;
        }
        if record.boss_hp_left.is_none() {
            record.boss_hp_left = m.boss_hp_left;
        }
        if record.is_cm.is_none() {
            record.is_cm = m.is_cm;
        }
        if record.is_lcm.is_none() {
            record.is_lcm = m.is_lcm;
        }
        if record.num_players.is_none() {
            record.num_players = m.num_players;
        }
        if record.boss_icon.is_none() {
            record.boss_icon = m.boss_icon;
        }
        if record.instance_name.is_none() {
            record.instance_name = m.instance_name;
        }
        record.dragonvoid_add_evidence = m.dragonvoid_add_evidence;
        record.local_fallback = true;
    }
}

// ─── Discord webhook ──────────────────────────────────────────────────────────

fn get_discord_headers(boss_clean: &str) -> (Option<&'static str>, Option<&'static str>) {
    match boss_clean {
        // Wing 1
        "valeguardian"
        | "gorseval"
        | "gorsevalthemultifarious"
        | "sabetha"
        | "sabethathesaboteur"
        | "spiritvale"
        | "spiritrun"
        | "traversethespiritwoods" => (Some("Heart of Thorns"), Some("Raid Wing 1 - Spirit Vale")),
        // Wing 2
        "slothasor" | "salvationpass" | "bandittrio" | "trio" | "matthias" | "matthiasgabrel" => (
            Some("Heart of Thorns"),
            Some("Raid Wing 2 - Salvation Pass"),
        ),
        // Wing 3
        "keepconstruct" | "kc" | "mcleod" | "xera" | "strongholdofthefaithful" => (
            Some("Heart of Thorns"),
            Some("Raid Wing 3 - Stronghold of the Faithful"),
        ),
        // Wing 4
        "cairn"
        | "cairntheindomitable"
        | "mursaatoverseer"
        | "mo"
        | "samarog"
        | "deimos"
        | "bastionofthepenitent" => (
            Some("Heart of Thorns"),
            Some("Raid Wing 4 - Bastion of the Penitent"),
        ),
        // Wing 5
        "soullesshorror" | "sh" | "riverofsouls" | "river" | "dhumm" | "dhuum" | "hallofchains" => {
            (Some("Path of Fire"), Some("Raid Wing 5 - Hall of Chains"))
        }
        // Wing 6
        "conjuredamalgamate" | "ca" | "largos" | "twinlargos" | "qadim" | "mythwrightgambit" => (
            Some("Path of Fire"),
            Some("Raid Wing 6 - Mythwright Gambit"),
        ),
        // Wing 7
        "adina" | "sabir" | "qadimthepeerless" | "peerless" | "keyofahdashim" => (
            Some("Path of Fire"),
            Some("Raid Wing 7 - The Key of Ahdashim"),
        ),
        // Wing 8
        "greer"
        | "greertheblightbringer"
        | "decima"
        | "decimathestormsinger"
        | "ura"
        | "urathesteamshrieker"
        | "mountbalrior" => (Some("Janthir Wilds"), Some("Raid Wing 8 - Mount Balrior")),
        // IBS Strikes
        "shiverpeakspass"
        | "icebroodconstruct"
        | "voiceofthefallen"
        | "clawofthefallen"
        | "voiceandclaw"
        | "kodanbrothers"
        | "fraenirofjormag"
        | "fraenir"
        | "boneskinner"
        | "whisperofjormag"
        | "whisper"
        | "coldwar"
        | "variniastormsounder" => (Some("Icebrood Saga Strikes"), None),
        // EoD Strikes
        "maitrin" | "captainmaitrin" | "aetherbladehideout" | "ankka" | "xunlaijadejunkyard"
        | "ministerli" | "kainengoverlook" | "dragonvoid" | "harvesttemple" | "oldlionscourt"
        | "prototypevermilion" => (Some("End of Dragons Strikes"), None),
        // SotO Strikes
        "dagda" | "cosmicobservatory" | "cerus" | "templeoffebe" => {
            (Some("Secrets of the Obscure Strikes"), None)
        }
        _ => (None, None),
    }
}

fn is_convergence(boss_clean: &str, num_players: Option<u32>) -> bool {
    if [
        "sorrow",
        "demonknight",
        "dreadwing",
        "hellsister",
        "umbriel",
    ]
    .contains(&boss_clean)
    {
        return true;
    }
    if [
        "greer",
        "greertheblightbringer",
        "decima",
        "decimathestormsinger",
        "ura",
        "urathesteamshrieker",
    ]
    .contains(&boss_clean)
    {
        return num_players.unwrap_or(0) > 10;
    }
    false
}

// Only Wings 1-3 raids lack Challenge Mode (Normal only). Wings 4-8 and specific strikes
// have CM; only Ura (raid) and Temple of Febe (strike) have Legendary CM. Boss eligibility
// is defined precisely in RAID_CM_INFO below.
// Per-boss Challenge Mode / Legendary CM eligibility, per GW2 raid & strike design
// (authoritative: GW2 Wiki). Keyed by cleaned boss name.
//   cm  = has Challenge Mode
//   lcm = has Legendary CM
struct RaidCmInfo {
    cm: bool,
    lcm: bool,
}
const RAID_CM_INFO: &[(&str, RaidCmInfo)] = &[
    // Wing 1-3: Normal mode only (no CM), except Keep Construct (Wing 3) which has CM
    (
        "keepconstruct",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "kc",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    // Wing 4: all bosses have CM
    (
        "cairn",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "cairntheindomitable",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "mursaatoverseer",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "samarog",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "deimos",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    // Wing 5: Soulless Horror + Dhuum have CM; River of Souls (pre-event) & Statues do not
    (
        "soullesshorror",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "riverofsouls",
        RaidCmInfo {
            cm: false,
            lcm: false,
        },
    ),
    (
        "dhuum",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    // Wing 6: all bosses have CM
    (
        "conjuredamalgamate",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "largostwins",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "twinlargos",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "qadim",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    // Wing 7: all bosses have CM
    (
        "cardinaladina",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "cardinalsabir",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "qadimthepeerless",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    // Wing 8: all bosses have CM; only Ura has LCM
    (
        "greer",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "greertheblightbringer",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "decima",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "decimathestormsinger",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "ura",
        RaidCmInfo {
            cm: true,
            lcm: true,
        },
    ),
    (
        "urathesteamshrieker",
        RaidCmInfo {
            cm: true,
            lcm: true,
        },
    ),
    // Strikes with CM; only Temple of Febe has LCM
    (
        "cosmicobservatory",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    // dps.report reports Temple of Febe as "Cerus" (the boss's in-game name);
    // treat both aliases as the same LCM-eligible fight.
    (
        "cerus",
        RaidCmInfo {
            cm: true,
            lcm: true,
        },
    ),
    (
        "templeoffebe",
        RaidCmInfo {
            cm: true,
            lcm: true,
        },
    ),
    (
        "aetherbladehideout",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "xunlaijadejunkyard",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "ankka",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "kainengoverlook",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    // dps.report returns the Harvest Temple boss as "Dragon Void" (boss NPC name)
    // and "Harvest Temple" (strike name). Both must be CM-eligible so the self-heal
    // re-derives isCM from dps.report for pre-fix logs stored as Some(false).
    (
        "dragonvoid",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "thedragonvoid",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    // dps.report returns the boss NPC name, not the strike name, for these fights:
    (
        "ministerli",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "oldlion",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "prototypevermilion",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "harvesttemple",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "harvesttemplecm",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "oldlionscourt",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    // dps.report labels Cosmic Observatory Challenge Mode with boss="Dagda", so Dagda
    // MUST be CM-eligible — otherwise the gate forces Normal Mode on a genuine CM log.
    (
        "dagda",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    // Janthir Wilds strike "Kela, Seneschal of Waves" (Guardian's Glade) — has CM
    (
        "kelaseneschalofwaves",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    (
        "kela",
        RaidCmInfo {
            cm: true,
            lcm: false,
        },
    ),
    // Visions of Eternity: Nexus of Eternity (Vloxx) — CM detected via 70M HP
    // threshold, matching Elite Insights v3.31's GetLogMode(). LCM supported via
    // 85M HP threshold (same EI detection).
    (
        "vloxx",
        RaidCmInfo {
            cm: true,
            lcm: true,
        },
    ),
];

// All Fractals of the Mists encounters have Challenge Mode (scale 100). This mirrors the
// frontend FRACTAL_BOSSES set so CM is never gated off for fractals on the Rust side.
pub(crate) const FRACTAL_BOSS_NAMES: &[&str] = &[
    "mama",
    "siaxthecorrupted",
    "ensolyssoftheendlesstorment",
    "ensolyssofendlesstorment",
    "skorvaldtheshattered",
    "artsariiv",
    "arkk",
    "aikeeperofthepeak",
    "ai",
    "kanaxaiscytheofsouls",
    "kanaxai",
    "eparchthelonelyking",
    "eparch",
    "captainmaitrin",
    "maitrin",
    "horrik",
    "aetherbladelet",
    "frizz",
    "jellyfishbeast",
    "jellyfish",
    "archdiviner",
    "thevoice",
    "deepstonevoice",
    "moltenberserker",
    "moltenfirestorm",
    "moltenboss",
    "moltenfirestormberserker",
    "chaosanomaly",
    "captaincrowe",
    "crowe",
    "shamanlornarr",
    "elementalsource",
    "jademaw",
    "bloomhunger",
    "mossman",
    "thaumanovaanomaly",
    "thaumanovaboss",
    "highpriestessamala",
    "amala",
    "ravingasura",
    "giganicus",
    "imbuedshaman",
    "siegemasterdulfy",
    "dulfy",
    "rampagingiceelemental",
    "dredgepowersuit",
    "rabidiceelemental",
    "whisperingshadow",
    "solitarythrone",
];

/// Quick Play exists only for specific Fractals of the Mists and Raid encounters.
/// Outside this allowlist the local EVTC buff-scan must be treated as unreliable,
/// so EI/dps.report is the sole source of truth for `is_quick_play`.
const QUICK_PLAY_BOSS_NAMES: &[&str] = &[
    // Fractals
    "aetherbladelet",
    "cliffside",
    "deepstonevoice",
    "kinfall",
    "moltenboss",
    "moltenfirestorm",
    "moltenberserker",
    "moltenfirestormberserker",
    "snowblind",
    "uncategorized",
    "aetherblade",
    "urbanbattleground",
    "volcanic",
    // Strikes
    "captainmaitrin",
    "dagda",
    "aetherbladehideout",
    "whisperofjormag",
    "boneskinner",
    "cosmicobservatory",
    "templeoffebe",
    "cerus", // Local EVTC parser / EI bossName returns "Cerus" for boss ID 25989
    "xunlaijadejunkyard",
    "ankka", // Local EVTC parser / EI bossName returns "Ankka" for boss ID 23957
    "oldlionscourt",
    // Old Lions Court watchknight variant names (EI reads the NPC name from
    // the agent table, which is "Prototype Vermilion" / "Prototype Arsenite" /
    // "Prototype Indigo" / "Prototype Gold", not the encounter name "Old Lions
    // Court"). Without these here, the allowlist gate silently drops the local
    // QP buff-scan result and the badge falls through to "Normal Mode".
    "prototypevermilion",
    "prototypearsenite",
    "prototypeindigo",
    "prototypegold",
    "kainengoverlook",
    "ministerli",
];
fn quick_play_boss(boss_clean: &str) -> bool {
    QUICK_PLAY_BOSS_NAMES.contains(&boss_clean)
}

/// Reduce a stored dps.report `url` (which is a full link like
/// `https://dps.report/<code>`) to the bare permalink code the getJson API expects.
/// Passing the full URL as `?permalink=` yields a broken double-`https://dps.report/`
/// request whose body isn't JSON, so the heal silently writes nothing. Stripping the
/// origin makes every call site correct without touching them individually.
fn dps_permalink(url: &str) -> String {
    url.trim()
        .trim_start_matches("https://dps.report/")
        .trim_start_matches("http://dps.report/")
        .to_string()
}

fn is_fractal_boss(boss_clean: &str) -> bool {
    FRACTAL_BOSS_NAMES.contains(&boss_clean)
}

fn raid_cm_info(boss_clean: &str) -> Option<&'static RaidCmInfo> {
    RAID_CM_INFO
        .iter()
        .find(|(n, _)| *n == boss_clean)
        .map(|(_, info)| info)
}

// Whether this (non-convergence) boss is allowed to carry Challenge Mode at all.
fn boss_cm_eligible(boss_clean: &str) -> bool {
    if is_fractal_boss(boss_clean) {
        return true;
    }
    raid_cm_info(boss_clean).map(|i| i.cm).unwrap_or(false)
}

// Whether this (non-convergence) boss can have Legendary CM.
fn boss_lcm_eligible(boss_clean: &str) -> bool {
    raid_cm_info(boss_clean).map(|i| i.lcm).unwrap_or(false)
}

/// The Dragon Council timeline is ONLY valid for The Dragonvoid (Harvest Temple).
/// dps.report sends `phases[]` for every fight, and several contain a dragon
/// fragment ("jormag" appears in both Whisper of Jormag and Fraenir of Jormag),
/// so the parser must never build a council for non-Dragonvoid bosses. Gate on
/// the canonical cleaned boss keys.
pub fn is_dragonvoid_boss(boss_clean: &str) -> bool {
    matches!(boss_clean, "dragonvoid" | "harvesttemple" | "thedragonvoid")
}

/// Pure routing predicate for per-webhook filters (Phase 2A). Decides whether a
/// given upload record should be posted to a webhook with the given filters.
/// Empty filters => post everything. Non-empty filters are AND'd across axes;
/// within `kinds`/`outcomes` the list is OR'd (any match passes that axis).
/// Classification reuses the exact signals the embed builder uses, so a log that
/// shows as a Raid in Discord also routes as a Raid here.
pub(crate) fn webhook_matches(f: &crate::config::WebhookFilters, r: &UploadRecord) -> bool {
    let clean_boss = r
        .boss_name
        .as_deref()
        .unwrap_or("unknown")
        .to_lowercase()
        .replace(|c: char| !c.is_ascii_alphanumeric(), "");
    let is_conv = r.is_convergence.unwrap_or(false) || is_convergence(&clean_boss, r.num_players);
    let (exp, _) = get_discord_headers(&clean_boss);
    let kind = if r.is_wvw == Some(true) {
        crate::config::EncounterKind::Wvw
    } else if is_conv {
        crate::config::EncounterKind::Convergence
    } else if is_fractal_boss(&clean_boss) {
        crate::config::EncounterKind::Fractal
    } else if exp.map(|e| e.contains("Strikes")).unwrap_or(false) {
        crate::config::EncounterKind::Strike
    } else if raid_cm_info(&clean_boss).is_some() {
        crate::config::EncounterKind::Raid
    } else {
        // Unknown / story / other: can't classify; only matches an empty filter set.
        return f.kinds.is_empty()
            && f.outcomes.is_empty()
            && f.only_cm.is_none()
            && f.only_lcm.is_none()
            && f.bosses.is_empty();
    };

    if !f.kinds.is_empty() && !f.kinds.contains(&kind) {
        return false;
    }

    if !f.outcomes.is_empty() {
        let outcome = if r.success == Some(true) {
            crate::config::EncounterOutcome::Kill
        } else {
            crate::config::EncounterOutcome::Wipe
        };
        if !f.outcomes.contains(&outcome) {
            return false;
        }
    }

    if let Some(want_cm) = f.only_cm {
        if (r.is_cm == Some(true)) != want_cm {
            return false;
        }
    }
    if let Some(want_lcm) = f.only_lcm {
        if (r.is_lcm == Some(true)) != want_lcm {
            return false;
        }
    }

    // specific boss names (cleaned form, substring OR within list — "ura" matches "urathesteamshrieker")
    if !f.bosses.is_empty()
        && !f.bosses.iter().any(|b| {
            let cb = b
                .replace(|c: char| !c.is_ascii_alphanumeric(), "")
                .to_lowercase();
            clean_boss.contains(&cb)
        })
    {
        return false;
    }
    true
}

/// Discord webhook POST with bounded retry + backoff (Phase A/C). Retries only on
/// transient faults — a transport error, HTTP 429 (rate limit), or a 5xx (Discord
/// hiccup). A persistent 4xx (bad URL / 401 / 404) is NOT retried: no point replaying
/// a doomed request. Backoff 3s -> 6s -> capped 30s, jittered to avoid lockstep.

/// Build the Discord `content` string from webhook's mention_roles tokens.
/// All non-empty tokens are space-separated so Discord renders every ping.
/// Falls back to legacy `mention` field if mention_roles is empty.
fn build_mention_str(
    mention_roles: &[crate::config::WebhookRole],
    mention: &Option<String>,
) -> Option<String> {
    if !mention_roles.is_empty() {
        let tokens: Vec<&str> = mention_roles
            .iter()
            .map(|r| r.token.trim())
            .filter(|t| !t.is_empty())
            .collect();
        if tokens.is_empty() {
            None
        } else {
            Some(tokens.join(" "))
        }
    } else {
        mention.clone()
    }
}

async fn send_discord_with_retry(
    client: &reqwest::Client,
    webhook_url: &str,
    record: &UploadRecord,
    mention: Option<&str>,
    thread_id: Option<&str>,
) -> bool {
    const MAX_TRIES: u32 = 3;
    let payload = build_webhook_payload(record, mention);
    let url = if let Some(tid) = thread_id {
        if tid.trim().is_empty() {
            webhook_url.to_string()
        } else {
            format!(
                "{}?thread_id={}",
                webhook_url.trim_end_matches('?'),
                tid.trim()
            )
        }
    } else {
        webhook_url.to_string()
    };
    for attempt in 1..=MAX_TRIES {
        match client.post(&url).json(&payload).send().await {
            Ok(r) => {
                let status = r.status();
                if status.is_success() {
                    return true;
                }
                // Retry only on rate-limit / server errors; 4xx is permanent.
                if !status.is_server_error() && status != reqwest::StatusCode::TOO_MANY_REQUESTS {
                    return false;
                }
                if attempt < MAX_TRIES {
                    let secs = (3u64 * 2u64.saturating_pow(attempt - 1)).min(30);
                    tokio::time::sleep(Duration::from_secs(secs)).await;
                }
            }
            Err(_) => {
                if attempt < MAX_TRIES {
                    let secs = (3u64 * 2u64.saturating_pow(attempt - 1)).min(30);
                    tokio::time::sleep(Duration::from_secs(secs)).await;
                }
            }
        }
    }
    false
}

/// Build the Discord webhook JSON payload.
/// Includes the embed always; adds `content` with mention string when non-empty.
fn build_webhook_payload(record: &UploadRecord, mention: Option<&str>) -> Value {
    let embed = build_discord_embed(record);
    match mention {
        Some(m) if !m.trim().is_empty() => json!({ "content": m, "embeds": [embed] }),
        _ => json!({ "embeds": [embed] }),
    }
}

/// Build the Discord rich-embed payload for an upload record (pure, testable).
/// Outcome color: green kill / red wipe / gold CM / purple LCM.
fn build_discord_embed(record: &UploadRecord) -> serde_json::Value {
    let clean_boss = record
        .boss_name
        .as_deref()
        .unwrap_or("unknown")
        .to_lowercase()
        .replace(|c: char| !c.is_ascii_alphanumeric(), "");

    let (exp_header, wing_title) = get_discord_headers(&clean_boss);

    let display_boss = match clean_boss.as_str() {
        "voiceandclaw" => "Voice and Claw of the Fallen",
        "oldlionscourt" => "Old Lion's Court",
        "aetherbladehideout" => "Aetherblade Hideout",
        "kainengoverlook" => "Kaineng Overlook",
        "xunlaijadejunkyard" => "Xunlai Jade Junkyard",
        "harvesttemple" => "Harvest Temple",
        "cosmicobservatory" => "Cosmic Observatory",
        "templeoffebe" => "Temple of Febe",
        "umbriel" => "Umbriel, Halberd of House Aurkus",
        "greer" | "greertheblightbringer" => "Greer, the Blightbringer",
        "decima" | "decimathestormsinger" => "Decima, the Stormsinger",
        "ura" | "urathesteamshrieker" => "Ura, the Steamshrieker",
        _ => record.boss_name.as_deref().unwrap_or("Unknown Encounter"),
    };

    let log_link = record.url.as_deref().unwrap_or("").to_string();
    let is_conv =
        record.is_convergence.unwrap_or(false) || is_convergence(&clean_boss, record.num_players);
    let is_kill = record.success == Some(true);

    let (color, outcome) = if !is_kill {
        (0xf87171, "Wipe".to_string())
    } else if record.is_lcm == Some(true) {
        (0xa855f7, "Legendary CM Kill".to_string())
    } else if record.is_cm == Some(true) {
        (0xfacc15, "Challenge Mode Kill".to_string())
    } else {
        (0x34d399, "Kill".to_string())
    };

    let title = if is_conv {
        let map_name = if [
            "greer",
            "greertheblightbringer",
            "decima",
            "decimathestormsinger",
            "ura",
            "urathesteamshrieker",
        ]
        .contains(&clean_boss.as_str())
        {
            "Janthir Wild"
        } else {
            "SoTo"
        };
        let cm_suffix = if record.is_cm.unwrap_or(false) {
            " CM"
        } else {
            " NM"
        };
        format!(
            "{} {}{} Convergences — {}",
            map_name,
            cm_suffix.trim(),
            if record.is_lcm == Some(true) {
                " (LCM)"
            } else {
                ""
            },
            display_boss
        )
    } else {
        display_boss.to_string()
    };

    let mut fields = Vec::new();
    if let Some(exp) = exp_header {
        fields.push(json!({ "name": "Expansion", "value": exp, "inline": false }));
    }
    if let Some(wing) = wing_title {
        fields.push(json!({ "name": "Wing", "value": wing, "inline": false }));
    }
    if is_conv {
        if record.is_wvw != Some(true) {
            fields.push(json!({ "name": "Mode", "value": if record.is_lcm == Some(true) { "Legendary CM" } else if record.is_cm.unwrap_or(false) { "Challenge Mode" } else { "Normal" }, "inline": false }));
        }
    }
    if record.is_wvw != Some(true) {
        fields.push(json!({ "name": "Result", "value": outcome, "inline": true }));
    }
    if let Some(d) = record.duration {
        fields.push(json!({ "name": "Duration", "value": format_duration(d), "inline": false }));
    }
    if let Some(n) = record.num_players {
        fields.push(json!({ "name": "Players", "value": n.to_string(), "inline": false }));
    }
    if record.is_wvw == Some(true) {
        if let Some(acc) = &record.recorded_account {
            fields.push(json!({ "name": "Recorded By", "value": acc, "inline": false }));
        }
        if let Some(t) = &record.recorded_at {
            fields.push(json!({ "name": "Date", "value": t, "inline": false }));
        }
        if let Some(ec) = record.wvw_enemy_count {
            fields.push(json!({ "name": "Enemies", "value": ec.to_string(), "inline": false }));
        }
    }
    if !log_link.is_empty() {
        let link_name = if record.is_wvw == Some(true) {
            "Full Report"
        } else {
            "Log"
        };
        fields.push(json!({ "name": link_name, "value": format!("[dps.report]({})", log_link), "inline": false }));
    }

    json!({
        "title": if record.is_wvw == Some(true) { record.map_id.map(wvw_map_name).unwrap_or_else(|| "World vs World".to_string()) } else { title },
        "color": color,
        "fields": fields,
        "footer": { "text": "Portal Protocol" }
    })
}

fn format_duration(secs: f64) -> String {
    let total = secs as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{}:{:02}", m, s)
}

// ─── Webhook audit log (Phase 2B) ─────────────────────────────────────────────
// A JSONL of every webhook delivery decision, so the user can answer retroactively
// "why did/didn't this log post to that webhook?" Lives in the config dir as
// `webhook_log.jsonl`, capped at WEBHOOK_LOG_MAX_LINES (oldest trimmed).

const WEBHOOK_LOG_MAX_LINES: usize = 1000;

/// Append one audit line for a webhook delivery decision. `evaluated` = whether
/// the webhook was even considered (filters passed / enabled). `reason` is a
/// short human string; `delivered` is Some only when we actually attempted a post.
fn log_webhook_attempt(
    app: &AppHandle,
    wh: &DiscordWebhook,
    record: &UploadRecord,
    evaluated: bool,
    reason: &str,
    delivered: Option<bool>,
) {
    let mut path = get_config_dir(app);
    path.push("webhook_log.jsonl");
    let ts = Utc::now().to_rfc3339();
    let line = serde_json::json!({
        "ts": ts,
        "webhook_id": wh.id,
        "webhook_label": wh.label,
        "boss": record.boss_name.clone().unwrap_or_default(),
        "outcome": if record.success == Some(true) { "kill" } else { "wipe" },
        "mode": if record.is_lcm == Some(true) { "lcm" } else if record.is_cm == Some(true) { "cm" } else { "nm" },
        "evaluated": evaluated,
        "reason": reason,
        "delivered": delivered,
    });
    if let Ok(s) = serde_json::to_string(&line) {
        append_trim_jsonl(&path, s);
    }
}

/// Append `line` to `path`, then if the file exceeds WEBHOOK_LOG_MAX_LINES, rewrite
/// it keeping only the most recent lines. Best-effort: any IO failure is swallowed
/// (the upload must never fail because the audit log did).
fn append_trim_jsonl(path: &std::path::Path, line: String) {
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = writeln!(f, "{}", line);
    }
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() > (WEBHOOK_LOG_MAX_LINES as u64 * 200) {
            if let Ok(content) = fs::read_to_string(path) {
                let lines: Vec<&str> = content.lines().collect();
                if lines.len() > WEBHOOK_LOG_MAX_LINES {
                    let keep = &lines[lines.len().saturating_sub(WEBHOOK_LOG_MAX_LINES)..];
                    let _ = fs::write(path, keep.join("\n") + "\n");
                }
            }
        }
    }
}

/// Fire a sample embed to a webhook to verify the URL + mention work (Phase 2B).
/// Not gated by filters — it's a manual smoke test.
#[tauri::command]
/// Send a test Discord embed for a webhook configuration.
pub async fn test_webhook(webhook: DiscordWebhook) -> Result<String, String> {
    if webhook.url.trim().is_empty() {
        return Err("Webhook URL is empty".to_string());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let sample = UploadRecord {
        file_name: "test-evtc".to_string(),
        file_path: String::new(),
        timestamp: String::new(),
        status: "Test".to_string(),
        stage: None,
        url: Some("https://dps.report/example".to_string()),
        boss_name: Some("Harvest Temple".to_string()),
        success: Some(true),
        duration: Some(183.0),
        is_cm: Some(true),
        cm_verified: Some(true),
        is_lcm: Some(false),
        is_quick_play: None,
        num_players: Some(10),
        players: None,
        error_msg: None,
        boss_hp_left: None,
        ca_arms: None,
        twin_largos: None,
        eyes: None,
        voice_claw: None,
        aetherblade: None,
        old_lions_court: None,
        diagnostics: None,
        is_convergence: Some(false),
        kaineng_phases: None,
        is_wvw: None,
        wvw_enemy_count: None,
        recorded_account: None,
        recorded_at: None,
        boss_duration: None,
        group_dps: None,
        is_story: Some(false),
        map_id: None,
        is_favorite: None,
        notes: Vec::new(),
        wingman_status: None,
        wingman_account: None,
        discord_pending: None,
        vl_rank: None,
        boss_icon: None,
        instance_name: None,
        bosses_hp: None,
        bosses_phases: None,
        local_fallback: false,
        dragonvoid_add_evidence: None,
        cerus_empowered_stacks: None,
        ura_health_regen: None,
        ei_done: None,
                upload_done: None,
                ei_log_id: None,
                ei_version: None,
                cm_source: None,
                lcm_source: None,
                qp_source: None,
            };
            let mention_str = if !webhook.mention_roles.is_empty() {
        let tokens: Vec<&str> = webhook
            .mention_roles
            .iter()
            .map(|r| r.token.trim())
            .filter(|t| !t.is_empty())
            .collect();
        if tokens.is_empty() {
            None
        } else {
            Some(tokens.join(" "))
        }
    } else {
        webhook.mention.clone()
    };
    let payload = build_webhook_payload(&sample, mention_str.as_deref());
    let mut test_url = webhook.url.clone();
    if let Some(ref tid) = webhook.thread_id {
        if !tid.trim().is_empty() {
            test_url = format!(
                "{}?thread_id={}",
                webhook.url.trim_end_matches('?'),
                tid.trim()
            );
        }
    }
    match client.post(&test_url).json(&payload).send().await {
        Ok(resp) => {
            let code = resp.status();
            if code.is_success() {
                Ok("Test post delivered".to_string())
            } else {
                Err(format!("Discord responded {}", code))
            }
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Read the most recent webhook audit lines (Phase 2B viewer).
#[tauri::command]
/// Read the webhook audit log (recent delivery attempts) from disk.
pub fn read_webhook_log(app: AppHandle, limit: usize) -> Vec<Value> {
    let mut path = get_config_dir(&app);
    path.push("webhook_log.jsonl");
    let limit = if limit == 0 { 200 } else { limit };
    match fs::read_to_string(&path) {
        Ok(content) => content
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .rev()
            .take(limit)
            .collect(),
        Err(_) => Vec::new(),
    }
}

// ─── JSON helper fns ──────────────────────────────────────────────────────────

fn vstr(v: &Value, key: &str) -> Option<String> {
    v.get(key)?.as_str().map(String::from)
}

fn vbool(v: &Value, key: &str) -> Option<bool> {
    v.get(key)?.as_bool()
}

fn vstr_val(v: &Value, key: &str) -> Option<String> {
    v.get(key)?.as_str().map(String::from)
}

// ─── Log Stats modal (player damage + boon breakdown from dps.report) ──────────
// Lazy-fetches the full dps.report getJson for a permalink and shapes ONLY the
// fields the Stats modal needs. Runs in Rust (not the browser) so there's no CORS
// exposure, and reuses the same timeout-guarded reqwest pattern as the history
// self-heals. Returns a compact typed struct — never the raw 20MB JSON.

#[derive(Debug, Serialize, Clone)]
pub struct BoonStat {
    id: u32,
    name: String,
    /// Uptime as a percentage (0–100), derived from dps.report's seconds-of-uptime
    /// over the fight duration.
    uptime_pct: f64,
    /// Stacks (for stacking boons like Might). 0 when not a stack boon.
    stacks: f64,
}

#[derive(Debug, Serialize, Clone)]
pub struct TargetStat {
    /// Positional index into the fight's `targets[]` (== dpsTargets index).
    id: usize,
    name: String,
    /// Total (all players) DPS dealt to this target — the arcdps-style "damage
    /// per target" column.
    dps: f64,
}

#[derive(Debug, Serialize, Clone)]
pub struct PlayerStat {
    name: String,
    account: String,
    profession: String,
    group: i64,
    dps: f64,
    cleave_dps: f64,
    quickness_pct: f64,
    alacrity_pct: f64,
    boons: Vec<BoonStat>,
}

#[derive(Debug, Serialize, Clone)]
pub struct LogStats {
    pub boss_name: String,
    pub duration_sec: f64,
    pub players: Vec<PlayerStat>,
    pub targets: Vec<TargetStat>,
    /// Total group DPS (all players, all targets).
    pub total_dps: f64,
}

/// One-shot payload for the Stats modal: the Rust-shaped combat stats AND the
/// raw dps.report JSON (consumed in-browser by the mechanic parser). Both come
/// from a single network fetch.
#[derive(Debug, Serialize, Clone)]
pub struct LogFull {
    pub stats: LogStats,
    /// Raw dps.report getJson. Dropped by the frontend when the modal closes.
    pub raw: Value,
}

/// Bounded LRU of the RAW dps.report getJson, keyed by permalink. `get_log_full`
/// fetches once and serves both the Rust-shaped combat stats AND the raw JSON
/// (for the in-browser mechanic parser) from this same entry — so the modal
/// issues exactly one 30MB+ fetch per log, never two.
// Bounded LRU of the RAW dps.report getJson, keyed by permalink. To keep RAM
// flat (the 1.5 GB bloat came from holding full 30-120 MB JSON Values in RAM),
// we only keep a LIST OF PERMALINKS in memory (LRU recency order) and read the
// JSON back from disk on demand. The disk file is the source of truth.
const RAW_CACHE_MAX: usize = 8;
static RAW_CACHE: std::sync::OnceLock<std::sync::Mutex<Vec<String>>> = std::sync::OnceLock::new();

fn get_log_cache_dir(app: &AppHandle) -> std::path::PathBuf {
    let mut dir = app
        .path()
        .app_cache_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("."));
    dir.push("log_cache");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn get_cache_file_path(app: &AppHandle, permalink: &str) -> std::path::PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    permalink.hash(&mut hasher);
    let hash = hasher.finish();
    let clean_link = permalink.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    let filename = format!("{}_{:x}.json", clean_link, hash);
    get_log_cache_dir(app).join(filename)
}

fn raw_cache_get(app: &AppHandle, permalink: &str) -> Option<Value> {
    // Memory holds only the permalink list (LRU recency); the JSON lives on disk.
    let path = get_cache_file_path(app, permalink);
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 120 * 1024 * 1024 {
            return None;
        }
    }
    if path.exists() {
        if let Ok(content) = std::fs::read_to_string(&path) {
            if let Ok(val) = serde_json::from_str::<Value>(&content) {
                // touch recency
                raw_cache_touch(permalink.to_string());
                return Some(val);
            }
        }
    }
    None
}

/// Mark a permalink as most-recently-used in the in-RAM LRU list (no disk write).
fn raw_cache_touch(permalink: String) {
    let cache = RAW_CACHE.get_or_init(|| std::sync::Mutex::new(Vec::new()));
    if let Ok(mut guard) = cache.lock() {
        guard.retain(|p| p != &permalink);
        guard.push(permalink);
        while guard.len() > RAW_CACHE_MAX {
            guard.remove(0);
        }
    }
}

fn raw_cache_put(app: &AppHandle, permalink: String, raw: Value) {
    // Memory: only track recency (a permalink string).
    raw_cache_touch(permalink.clone());
    // Disk: write the full JSON (overwrites any prior copy).
    let path = get_cache_file_path(&app, &permalink);
    if let Ok(json_str) = serde_json::to_string(&raw) {
        let tmp_path = path.with_extension("tmp");
        if std::fs::write(&tmp_path, json_str).is_ok() {
            let _ = std::fs::rename(tmp_path, path);
        }
    }
    // Bound the on-disk log_cache/ so it cannot grow without limit.
    raw_cache_prune_disk(app);
}

/// Keep the on-disk dps.report JSON cache bounded (newest N files). N comes
/// from the `log_cache_max_files` setting (0 = unbounded / legacy behaviour).
fn raw_cache_prune_disk(app: &AppHandle) {
    let cap = crate::config::load_config(app).log_cache_max_files;
    if cap == 0 {
        return; // unbounded
    }
    let dir = get_log_cache_dir(app);
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("json") {
                if let Ok(meta) = std::fs::metadata(&p) {
                    if let Ok(m) = meta.modified() {
                        files.push((m, p));
                    }
                }
            }
        }
    }
    if files.len() <= cap {
        return;
    }
    files.sort_by(|a, b| b.0.cmp(&a.0)); // newest first
    for (_, p) in files.iter().skip(cap) {
        let _ = std::fs::remove_file(p);
    }
}

/// Calculate total size (in bytes) and file count of the local dps.report JSON disk cache.
#[tauri::command]
/// Returns (size_bytes, file_count) of the local EI JSON cache directory.
pub async fn get_cache_size(app: AppHandle) -> Result<(u64, usize), String> {
    let dir = get_log_cache_dir(&app);
    let mut total_bytes: u64 = 0;
    let mut file_count: usize = 0;

    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    total_bytes += meta.len();
                    file_count += 1;
                }
            }
        }
    }
    Ok((total_bytes, file_count))
}

fn raw_cache_remove(app: &AppHandle, permalink: &str) {
    // Remove from memory cache if present.
    let cache = RAW_CACHE.get_or_init(|| std::sync::Mutex::new(Vec::new()));
    if let Ok(mut guard) = cache.lock() {
        guard.retain(|p| p != permalink);
    }
    // Remove from disk cache if present.
    let path = get_cache_file_path(app, permalink);
    let _ = std::fs::remove_file(&path);
}

/// Purge all cached dps.report JSON files from disk and memory to free up space.
#[tauri::command]
/// Delete all cached EI JSON files from disk.
pub async fn clear_log_cache(app: AppHandle) -> Result<(), String> {
    // Clear memory cache
    let cache = RAW_CACHE.get_or_init(|| std::sync::Mutex::new(Vec::new()));
    if let Ok(mut guard) = cache.lock() {
        guard.clear();
    }
    // Clear disk cache
    let dir = get_log_cache_dir(&app);
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    Ok(())
}

/// Trim the on-disk log cache to the configured `log_cache_max_files` cap
/// immediately (called when the user changes the Storage slider, so a lower
/// value prunes old files right away instead of waiting for the next upload).
#[tauri::command]
/// Prune the oldest EI cache files to stay under the configured cap.
pub async fn prune_log_cache(app: AppHandle) -> Result<(), String> {
    raw_cache_prune_disk(&app);
    crate::ei_runner::ei_cache_prune_disk(&app);
    Ok(())
}

/// Invalidate the cached dps.report JSON for a single permalink.
/// Used when a log is deleted so a later re-upload fetches fresh data.
#[tauri::command]
/// Remove one EI cache entry by permalink (e.g. after log deletion).
pub async fn invalidate_log_cache(app: AppHandle, permalink: String) -> Result<(), String> {
    raw_cache_remove(&app, &permalink);
    Ok(())
}

/// Calculate total size (in bytes) and entry count of the history/analytics database file.
#[tauri::command]
/// Returns (size_bytes, file_count) of the history database cache.
pub async fn get_history_cache_size(app: AppHandle) -> Result<(u64, usize), String> {
    // After the SQLite migration the history lives in history.db, not history.json.
    // Prefer the DB file when present so the reported size reflects reality.
    let path = if crate::db::db_exists(&app) {
        crate::db::get_db_path(&app)
    } else {
        crate::config::get_history_path(&app)
    };
    let mut total_bytes: u64 = 0;
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.is_file() {
            total_bytes = meta.len();
        }
    }
    let history = crate::config::load_history(&app);
    let record_count = history.len();
    Ok((total_bytes, record_count))
}

/// Clear/empty all saved history logs and analytics data.
#[tauri::command]
/// Delete the entire history cache database.
pub async fn clear_history_cache(app: AppHandle) -> Result<(), String> {
    crate::config::save_history(&app, &[])?;
    crate::config::invalidate_history_set(&app);
    Ok(())
}

/// Returns (db_file_bytes, reclaimable_bytes, record_count) for the History DB.
#[tauri::command]
pub async fn get_history_db_stats(app: AppHandle) -> Result<(u64, u64, usize), String> {
    let path = crate::db::get_db_path(&app);
    let mut total_bytes: u64 = 0;
    for suffix in ["", "-wal", "-shm"] {
        let p = if suffix.is_empty() {
            path.clone()
        } else {
            PathBuf::from(format!("{}{}", path.display(), suffix))
        };
        if let Ok(meta) = std::fs::metadata(&p) {
            if meta.is_file() {
                total_bytes += meta.len();
            }
        }
    }
    let (reclaimable, count) = match crate::db::open_db(&app) {
        Ok(conn) => {
            let page_size: i64 = conn
                .query_row("PRAGMA page_size", [], |r| r.get(0))
                .unwrap_or(0);
            let freelist: i64 = conn
                .query_row("PRAGMA freelist_count", [], |r| r.get(0))
                .unwrap_or(0);
            let count: usize = conn
                            .query_row("SELECT COUNT(*) FROM history", [], |r| r.get::<_, i64>(0))
                            .unwrap_or(0) as usize;
            (freelist * page_size, count)
        }
        Err(_) => (0, crate::config::load_history(&app).len()),
    };
    Ok((total_bytes, reclaimable.max(0) as u64, count))
}

/// Compact the History DB (VACUUM) and checkpoint WAL.
#[tauri::command]
pub async fn vacuum_history_db(app: AppHandle) -> Result<(), String> {
    let conn = crate::db::open_db(&app)?;
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Rebuild all indexes in the History DB.
#[tauri::command]
pub async fn reindex_history_db(app: AppHandle) -> Result<(), String> {
    let conn = crate::db::open_db(&app)?;
    conn.execute_batch("REINDEX;").map_err(|e| e.to_string())?;
    Ok(())
}

/// Run PRAGMA integrity_check; returns true if "ok".
#[tauri::command]
pub async fn check_history_db_integrity(app: AppHandle) -> Result<bool, String> {
    let conn = crate::db::open_db(&app)?;
    let result: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    Ok(result.eq_ignore_ascii_case("ok"))
}

/// Create a unique backup path in `dir` without overwriting an existing file.
fn make_backup_path(dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("create backup folder: {e}"))?;
    for _ in 0..100 {
        let stamp = Utc::now().format("%Y%m%d-%H%M%S");
        let nonce = Utc::now().timestamp_micros();
        let path = dir.join(format!("history-{stamp}-{nonce}.db"));
        if !path.exists() {
            return Ok(path);
        }
    }
    Err("could not create a unique backup filename".to_string())
}

/// Write a consistent, verified copy of `src` to `dest`.
///
/// SQLite's online backup API reads the live database, including WAL content,
/// and can run while writers are active. The copy is written to a temp file,
/// checked with `PRAGMA integrity_check`, and only then renamed into place, so
/// a failed or partial backup never replaces a good backup.
fn backup_sqlite_file(src: &Path, dest: &Path) -> Result<(), String> {
    if !src.exists() {
        return Err("history.db does not exist".to_string());
    }
    let tmp = dest.with_file_name(format!(
        ".{}.tmp-{}",
        dest.file_name().and_then(|s| s.to_str()).unwrap_or("history.db"),
        Utc::now().timestamp_micros()
    ));
    let _ = fs::remove_file(&tmp);

    let result = (|| -> Result<(), String> {
            let src_conn = rusqlite::Connection::open(src)
                .map_err(|e| format!("open history.db: {e}"))?;
            src_conn
                .busy_timeout(Duration::from_secs(5))
                .map_err(|e| format!("set backup busy timeout: {e}"))?;
            let mut dst_conn = rusqlite::Connection::open(&tmp)
                .map_err(|e| format!("create backup temp file: {e}"))?;
            dst_conn
                .busy_timeout(Duration::from_secs(5))
                .map_err(|e| format!("set backup busy timeout: {e}"))?;
            {
                let backup = rusqlite::backup::Backup::new(&src_conn, &mut dst_conn)
                    .map_err(|e| format!("start backup: {e}"))?;
                backup
                    .run_to_completion(100, Duration::from_millis(0), None)
                    .map_err(|e| format!("run backup: {e}"))?;
            }
            drop(dst_conn);

            let verify = rusqlite::Connection::open(&tmp)
                .map_err(|e| format!("open backup for verification: {e}"))?;
            let mut stmt = verify
                .prepare("PRAGMA integrity_check")
                .map_err(|e| format!("verify backup: {e}"))?;
            let mut rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| format!("verify backup: {e}"))?;
            let mut ok = true;
            let mut first_error = String::new();
            while let Some(row) = rows.next() {
                let result = row.map_err(|e| format!("verify backup: {e}"))?;
                if !result.eq_ignore_ascii_case("ok") {
                    ok = false;
                    if first_error.is_empty() {
                        first_error = result;
                    }
                }
            }
            if !ok {
                return Err(format!("backup verification failed: {first_error}"));
            }
            Ok(())
        })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result?;

    fs::rename(&tmp, dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("install backup: {e}")
    })?;
    Ok(())
}

/// Auto-backup history.db if the last auto backup is older than `days` days,
/// or when `force` is true. Keeps at most `keep` auto backups (newest first);
/// manual backups are stored separately and are never pruned.
/// Returns (backed_up, path_or_reason).
#[tauri::command]
pub async fn auto_backup_if_stale(
    app: AppHandle,
    days: u64,
    keep: usize,
    force: bool,
) -> Result<(bool, String), String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    let backup_dir = dir.join("history_backups").join("auto");
    std::fs::create_dir_all(&backup_dir).map_err(|e| e.to_string())?;

    // Find newest auto backup mtime.
    let mut newest: Option<std::time::SystemTime> = None;
    if let Ok(entries) = std::fs::read_dir(&backup_dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("db") {
                if let Ok(meta) = e.metadata() {
                    if let Ok(mtime) = meta.modified() {
                        if newest.map(|n| mtime > n).unwrap_or(true) {
                            newest = Some(mtime);
                        }
                    }
                }
            }
        }
    }

    let stale = match newest {
        None => true,
        Some(t) => {
            let age = std::time::SystemTime::now()
                .duration_since(t)
                .unwrap_or_default();
            age.as_secs() > days * 24 * 3600
        }
    };

    if !force && !stale {
        // Still prune to retention.
        prune_backups(&backup_dir, keep);
        return Ok((false, "backup up to date".into()));
    }

    let src = crate::db::get_db_path(&app);
    if !src.exists() {
        return Ok((false, "no history.db".into()));
    }
    let dest = make_backup_path(&backup_dir)?;
    backup_sqlite_file(&src, &dest).map_err(|e| format!("backup failed: {e}"))?;
    prune_backups(&backup_dir, keep);
    Ok((true, dest.display().to_string()))
}

fn prune_backups(dir: &std::path::Path, keep: usize) {
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("db") {
                if let Ok(meta) = e.metadata() {
                    if let Ok(mtime) = meta.modified() {
                        files.push((mtime, p));
                    }
                }
            }
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0)); // newest first
    for (_, p) in files.into_iter().skip(keep) {
        let _ = std::fs::remove_file(p);
    }
}
/// Force-close the main window from the backend (bypasses JS close-requested flow).
#[tauri::command]
pub async fn force_close_window(app: AppHandle) -> Result<(), String> {
    // `destroy()` needs the core:window:allow-destroy permission, which the
    // app's capabilities don't grant, so the Close button left the process
    // alive after showing the backup modal. Exit the process instead; the
    // frontend already ran the backup before enabling this button.
    app.exit(0);
    Ok(())
}

/// Create a consistent, verified backup of history.db and return its path.
/// Manual backups are kept in history_backups/manual and are not pruned.
#[tauri::command]
pub async fn backup_history_db(app: AppHandle) -> Result<String, String> {
    let src = crate::db::get_db_path(&app);
    if !src.exists() {
        return Err("history.db does not exist".into());
    }
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    let backup_dir = dir.join("history_backups").join("manual");
    let dest = make_backup_path(&backup_dir)?;
    backup_sqlite_file(&src, &dest).map_err(|e| format!("backup failed: {e}"))?;
    Ok(dest.display().to_string())
}
/// returns both the raw JSON (for the in-browser mechanic parser) and the
/// Rust-shaped combat `LogStats` (for the Combat tab). Served from a raw-JSON
/// cache so re-opening the modal never re-downloads. The raw `Value` is dropped
/// by the frontend when the modal unmounts, so nothing leaks.
#[tauri::command]
/// Fetch the full log JSON for a permalink (from dps.report or local cache).
pub async fn get_log_full(app: AppHandle, permalink: String) -> Result<LogFull, String> {
    // LOCAL EI PATH: if a locally-parsed EI result was cached at upload time,
    // serve it — no dps.report getJson fetch. Falls back to dps.report below
    // when EI is disabled or no local result exists.
    if crate::ei_runner::ei_enabled() {
        if let Some(ei_raw) = crate::ei_runner::cached_ei_report(&app, &permalink) {
            let stats = shape_log_stats(&ei_raw);
            return Ok(LogFull { stats, raw: ei_raw });
        }
    }
    let raw = match raw_cache_get(&app, &permalink) {
        Some(cached) => cached,
        None => {
            const MAX_BYTES: u64 = 120 * 1024 * 1024;
            let url = format!("https://dps.report/getJson?permalink={}", permalink);
            let resp = stats_client()
                .get(&url)
                .send()
                .await
                .map_err(|e| format!("dps.report request failed: {}", e))?;
            if !resp.status().is_success() {
                return Err(format!("dps.report returned HTTP {}", resp.status()));
            }
            let mut stream = resp.bytes_stream();
            let mut buf: Vec<u8> = Vec::with_capacity(4 * 1024 * 1024);
            use futures_util::StreamExt;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|e| format!("dps.report download error: {}", e))?;
                buf.extend_from_slice(&chunk);
                if buf.len() as u64 > MAX_BYTES {
                    return Err("dps.report response too large (>120MB)".to_string());
                }
            }
            let json: Value = serde_json::from_slice(&buf)
                .map_err(|e| format!("invalid dps.report response: {}", e))?;
            drop(buf);
            raw_cache_put(&app, permalink.clone(), json.clone());
            json
        }
    };

    let stats = shape_log_stats(&raw);
    let log_full = LogFull {
        stats,
        raw: raw.clone(),
    };

    let api_cm = raw.get("isCM").and_then(|v| v.as_bool());
    let api_lcm = is_legendary_cm(&raw);
    let api_players = extract_api_roles(&raw);

    let mut update: Option<(String, crate::uploader::UploadRecord)> = None;
    {
        let snapshot = crate::config::load_history(&app);
        for rec in snapshot.iter() {
            if rec.url.as_deref() == Some(permalink.as_str()) {
                let mut rec_copy = rec.clone();
                let mut changed = false;
                // Mode flags set by EI enrichment at upload time are authoritative.
                // This manual refresh only fills missing values or upgrades to
                // CM/LCM — it never downgrades an existing CM/LCM flag, because
                // dps.report does not reliably report Ura LCM.
                if rec_copy.is_cm.is_none() {
                    rec_copy.is_cm = api_cm;
                    changed = true;
                } else if api_cm == Some(true) && rec_copy.is_cm != Some(true) {
                    rec_copy.is_cm = Some(true);
                    changed = true;
                }
                if rec_copy.is_lcm.is_none() {
                    rec_copy.is_lcm = Some(api_lcm);
                    changed = true;
                } else if api_lcm && rec_copy.is_lcm != Some(true) {
                    rec_copy.is_lcm = Some(true);
                    changed = true;
                }
                if let Some(ref local_players) = rec_copy.players.clone() {
                    let merged = merge_roles(local_players.clone(), &api_players);
                    rec_copy.players = Some(merged);
                    changed = true;
                } else if !api_players.is_empty() {
                    rec_copy.num_players = Some(api_players.len() as u32);
                    rec_copy.players = Some(api_players);
                    changed = true;
                }
                if changed {
                    update = Some((rec_copy.file_path.clone(), rec_copy));
                }
                break;
            }
        }
    }
    if let Some((fp, rec_copy)) = update {
        let mut map = std::collections::HashMap::new();
        map.insert(fp, rec_copy);
        let _ = crate::config::merge_history_updates(&app, &map);
    }

    Ok(log_full)
}

/// Fetches the local EI parse result by file path (used while the log is still uploading).
#[tauri::command]
/// Fetch the full log JSON for a local file path (from local EI cache).
pub async fn get_local_log_full(app: AppHandle, file_path: String) -> Result<LogFull, String> {
    if !crate::ei_runner::ei_enabled() {
        return Err("Local EI is disabled — enable it in settings to use offline Stats.".into());
    }
    if let Some(ei_raw) = crate::ei_runner::cached_local_ei_report(&app, &file_path) {
        let stats = shape_log_stats(&ei_raw);
        return Ok(LogFull { stats, raw: ei_raw });
    }
    Err("No local EI cache for this log yet — the parse may still be running.".into())
}

// Stable Guild Wars 2 API buff ids we surface as columns. Keyed by id so we can
// pull the value straight out of each player's `buffUptimes` array.
const BOON_IDS: &[u32] = &[
    1187,  // Quickness
    30328, // Alacrity
    717,   // Protection
    740,   // Might (stacks)
    718,   // Regeneration
    725,   // Fury
    726,   // Vigor
    719,   // Swiftness
    743,   // Aegis
    1122,  // Stability
    26980, // Resistance
    873,   // Resolution
];

/// Shared reqwest client for dps.report stats fetches. Reused across calls so
/// TCP/TLS connections are pooled (keep-alive) instead of rebuilt per click —
/// less connection churn on a flaky WiFi link.
fn stats_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(4)
            .build()
            .expect("stats client build")
    })
}

/// Shapes the raw dps.report getJson into the compact `LogStats` the Combat
/// tab renders. Pure/sync — called by `get_log_full` after the (cached) fetch,
/// so parsing never repeats across modal re-opens.
pub fn shape_log_stats(json: &Value) -> LogStats {
    let duration_sec = json
        .get("durationMS")
        .and_then(|v| v.as_f64())
        .map(|ms| ms / 1000.0)
        .or_else(|| json.get("duration").and_then(|v| v.as_f64()))
        .unwrap_or(1.0);

    let boss_name = json
        .get("fightName")
        .and_then(|v| v.as_str())
        .or_else(|| json.get("name").and_then(|v| v.as_str()))
        .unwrap_or("Encounter")
        .to_string();

    // buffMap: id (as string) -> { name, ... }. Labels boon columns.
    let buff_map = json.get("buffMap").and_then(|v| v.as_object());

    // Targets (bosses): the `targets[]` array order matches each player's
    // `dpsTargets[]` positional index, so we key BOTH names and summed DPS by
    // that index (NOT by the target's internal id).
    let targets_raw = json.get("targets").and_then(|v| v.as_array());
    let mut target_totals: std::collections::HashMap<usize, f64> = std::collections::HashMap::new();
    let mut target_names: std::collections::HashMap<usize, String> =
        std::collections::HashMap::new();
    if let Some(tr) = targets_raw {
        for (idx, t) in tr.iter().enumerate() {
            let name = t
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Boss")
                .to_string();
            target_names.insert(idx, name);
        }
    }

    // Boss-target indices: dps.report's own `phases[0].targets` lists the "real"
    // boss entities (e.g. Cerus + Embodiments), excluding trash adds like the
    // Malicious Shadows. Summing a player's dps over exactly these indices yields
    // the dps.report "Target" column. Fallback to primary target [0] if absent.
    let boss_indices: std::collections::HashSet<usize> = json
        .get("phases")
        .and_then(|v| v.as_array())
        .and_then(|ph| ph.first())
        .and_then(|p0| p0.get("targets"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_u64().map(|n| n as usize))
                .collect()
        })
        .filter(|s: &std::collections::HashSet<usize>| !s.is_empty())
        .unwrap_or_else(|| std::iter::once(0usize).collect());

    let empty_arr: Vec<Value> = Vec::new();
    let players_raw = json
        .get("players")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty_arr);
    let mut players: Vec<PlayerStat> = Vec::with_capacity(players_raw.len());
    let mut total_dps = 0.0;

    for p in players_raw {
        let name = vstr_val(p, "name").unwrap_or_default();
        let account = vstr_val(p, "account").unwrap_or_default();
        let profession = vstr_val(p, "profession").unwrap_or_default();
        let group = p.get("group").and_then(|v| v.as_i64()).unwrap_or(0);

        // `dpsAll` is an ARRAY in the live schema (index 0 = all-targets
        // aggregate); the string-key form `.get("0")` returns None on an array
        // and zeroes every player. Index robustly. This is the TOTAL damage to
        // everything -> the "Cleave" column (dps.report "All").
        let all_dps = p
            .get("dpsAll")
            .and_then(|v| {
                if let Some(arr) = v.as_array() {
                    arr.first()
                } else {
                    v.get("0")
                }
            })
            .and_then(|v| v.get("dps"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);

        // Per-target DPS: sum each target's damage. The player's boss DPS (the
        // dps.report "Target" column, our DPS column) is the sum over the
        // boss-target indices from phases[0].targets; the rest fills per-target
        // columns and the group target totals.
        // WvW: boss target is "Enemy Players" (index 0); use only that.
        let is_wvw = json
            .get("targets")
            .and_then(|t| t.as_array())
            .map(|arr| {
                arr.len() == 1
                    && arr[0]
                        .get("name")
                        .and_then(|n| n.as_str())
                        .map(|s| s.to_lowercase().contains("enemy"))
                        .unwrap_or(false)
                    || arr.iter().any(|tgt| {
                        tgt.get("name")
                            .and_then(|n| n.as_str())
                            .map(|s| s.eq_ignore_ascii_case("Enemy Players"))
                            .unwrap_or(false)
                    })
            })
            .unwrap_or(false);

        let mut boss_dps = 0.0;
        if let Some(dps_targets) = p.get("dpsTargets").and_then(|v| v.as_array()) {
            if is_wvw {
                // WvW: show total damage (not DPS) to match dps.report's Damage column.
                if let Some(dt) = dps_targets.first() {
                    boss_dps = dt
                        .get(0)
                        .and_then(|v| v.get("damage"))
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                }
            } else {
                for (idx, dt) in dps_targets.iter().enumerate() {
                    let t_dps = dt
                        .get(0)
                        .and_then(|v| v.get("dps"))
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                    *target_totals.entry(idx).or_insert(0.0) += t_dps;
                    if boss_indices.contains(&idx) {
                        boss_dps += t_dps;
                    }
                }
            }
        }
        // DPS = boss damage (dps.report Target); Cleave = total (dps.report All).
        let dps = boss_dps;
        let cleave_dps = if is_wvw {
            p.get("dpsAll")
                .and_then(|v| {
                    if let Some(arr) = v.as_array() {
                        arr.first()
                    } else {
                        v.get("0")
                    }
                })
                .and_then(|v| v.get("damage"))
                .and_then(|v| v.as_f64())
                .unwrap_or(all_dps)
        } else {
            all_dps
        };
        total_dps += dps;

        // Boon uptimes from buffUptimesActive: [{ id, buffData:[{ uptime, presence }] }].
        // We use the **Active** variant (= dps.report's "Phase Active Duration"
        // denominator) rather than plain `buffUptimes` (= "Phase Duration"). The
        // active denominator only counts time the player was alive/in-combat, so
        // deaths/downstates don't artificially drag the % down — this is the fair
        // measure of boon-keeping quality and matches dps.report's headline boon
        // number. Verified on real logs: Hollow Sovereign Quickness 93.1% (Phase
        // Duration) vs 94.1% (Phase Active).
        // Fall back to `buffUptimes` for logs/JSONs that lack the Active array.
        // IMPORTANT (verified against real dps.report JSON):
        //   • buffData[0].uptime is ALREADY a percentage for non-stacking boons
        //     (e.g. Quickness 93.996 == 93.996%). Do NOT divide by duration.
        //   • For stacking boons (Might, Stability) uptime == average stacks, and
        //     `presence` holds the % of time the boon was present.
        //   • buffMap keys are PREFIXED with "b" (e.g. "b1187"), not the raw id.
        let buff_uptimes = p
            .get("buffUptimesActive")
            .and_then(|v| v.as_array())
            .or_else(|| p.get("buffUptimes").and_then(|v| v.as_array()))
            .unwrap_or(&empty_arr);
        let mut quickness_pct = 0.0;
        let mut alacrity_pct = 0.0;
        let mut boons: Vec<BoonStat> = Vec::new();
        for bu in buff_uptimes {
            let id = bu.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            if !BOON_IDS.contains(&id) {
                continue;
            }
            let bd0 = bu
                .get("buffData")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.first());
            let raw_uptime = bd0
                .and_then(|b| b.get("uptime"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let raw_presence = bd0
                .and_then(|b| b.get("presence"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);

            // buffMap entry (key is "b<id>") gives name + whether it stacks.
            let map_entry = buff_map.and_then(|m| m.get(&format!("b{}", id)));
            let stacking = map_entry
                .and_then(|v| v.get("stacking"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let name = map_entry
                .and_then(|v| v.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("Boon")
                .to_string();

            // For stacking boons: stacks = uptime value, uptime% = presence.
            // For non-stacking boons: uptime% = uptime value, stacks = 0.
            let (uptime_pct, stacks) = if stacking {
                (raw_presence, raw_uptime)
            } else {
                (raw_uptime, 0.0)
            };

            if id == 1187 {
                quickness_pct = uptime_pct;
            } else if id == 30328 {
                alacrity_pct = uptime_pct;
            }
            boons.push(BoonStat {
                id,
                name,
                uptime_pct,
                stacks,
            });
        }

        players.push(PlayerStat {
            name,
            account,
            profession,
            group,
            dps,
            cleave_dps,
            quickness_pct,
            alacrity_pct,
            boons,
        });
    }

    // Build target list (sorted by id) with summed DPS.
    let mut targets: Vec<TargetStat> = target_totals
        .into_iter()
        .map(|(id, dps)| TargetStat {
            id,
            name: target_names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| format!("Target {}", id)),
            dps,
        })
        .collect();
    targets.sort_by_key(|t| t.id);

    // Sort players by DPS descending (default view).
    players.sort_by(|a, b| {
        b.dps
            .partial_cmp(&a.dps)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    LogStats {
        boss_name,
        duration_sec,
        players,
        targets,
        total_dps,
    }
}

#[cfg(test)]
mod min_fight_duration_tests {
    use super::is_min_fight_duration;

    #[test]
    fn min_fight_threshold_boundaries() {
        assert!(is_min_fight_duration(Some(11.999), 12.0));
        assert!(!is_min_fight_duration(Some(12.0), 12.0));
        assert!(is_min_fight_duration(Some(1.0), 2.0));
        assert!(!is_min_fight_duration(Some(2.0), 2.0));
        assert!(!is_min_fight_duration(None, 12.0));
        assert!(!is_min_fight_duration(Some(0.0), 12.0));
    }
}

#[cfg(test)]
mod discord_embed_tests {
    use super::*;

    fn rec() -> UploadRecord {
        UploadRecord {
            file_name: String::new(),
            file_path: String::new(),
            timestamp: String::new(),
            status: String::new(),
            stage: None,
            url: None,
            boss_name: None,
            success: None,
            duration: None,
            is_cm: None,
            cm_verified: None,
            is_lcm: None,
            num_players: None,
            players: None,
            error_msg: None,
            boss_hp_left: None,
            ca_arms: None,
            twin_largos: None,
            eyes: None,
            voice_claw: None,
            aetherblade: None,
            old_lions_court: None,
            diagnostics: None,
            is_convergence: None,
            is_wvw: None,
            wvw_enemy_count: None,
            recorded_account: None,
            recorded_at: None,
            boss_duration: None,
            group_dps: None,
            is_quick_play: None,
            is_story: None,
            map_id: None,
            notes: Vec::new(),
            wingman_status: None,
            wingman_account: None,
            discord_pending: None,
            vl_rank: None,
            boss_icon: None,
            instance_name: None,
            bosses_hp: None,
            bosses_phases: None,
            local_fallback: false,
            dragonvoid_add_evidence: None,
            cerus_empowered_stacks: None,
            ura_health_regen: None,
            ei_done: None,
            upload_done: None,
            ei_log_id: None,
            ei_version: None,
            kaineng_phases: None,
            is_favorite: None,
            cm_source: None,
            lcm_source: None,
            qp_source: None,
        }
    }

    fn field_value(e: &serde_json::Value, name: &str) -> Option<String> {
        e["fields"].as_array().and_then(|f| {
            f.iter()
                .find(|x| x["name"] == name)
                .and_then(|x| x["value"].as_str().map(String::from))
        })
    }

    #[test]
    fn kill_is_green_with_result() {
        let mut r = rec();
        r.boss_name = Some("Cerus, the Sacrifice".into());
        r.success = Some(true);
        let e = build_discord_embed(&r);
        assert_eq!(e["color"], 0x34d399);
        assert_eq!(field_value(&e, "Result").as_deref(), Some("Kill"));
        assert_eq!(e["footer"]["text"], "Portal Protocol");
    }

    #[test]
    fn wipe_is_red() {
        let mut r = rec();
        r.boss_name = Some("Cerus".into());
        r.success = Some(false);
        let e = build_discord_embed(&r);
        assert_eq!(e["color"], 0xf87171);
        assert_eq!(field_value(&e, "Result").as_deref(), Some("Wipe"));
    }

    #[test]
    fn cm_kill_is_gold() {
        let mut r = rec();
        r.boss_name = Some("Cerus".into());
        r.success = Some(true);
        r.is_cm = Some(true);
        let e = build_discord_embed(&r);
        assert_eq!(e["color"], 0xfacc15);
        assert_eq!(
            field_value(&e, "Result").as_deref(),
            Some("Challenge Mode Kill")
        );
    }

    #[test]
    fn lcm_kill_is_purple() {
        let mut r = rec();
        r.boss_name = Some("Ura, the Steamshrieker".into());
        r.success = Some(true);
        r.is_lcm = Some(true);
        let e = build_discord_embed(&r);
        assert_eq!(e["color"], 0xa855f7);
        assert_eq!(
            field_value(&e, "Result").as_deref(),
            Some("Legendary CM Kill")
        );
    }

    #[test]
    fn duration_and_players_fields_present() {
        let mut r = rec();
        r.boss_name = Some("Greer".into());
        r.success = Some(true);
        r.duration = Some(125.0);
        r.num_players = Some(10);
        let e = build_discord_embed(&r);
        assert_eq!(field_value(&e, "Duration").as_deref(), Some("2:05"));
        assert_eq!(field_value(&e, "Players").as_deref(), Some("10"));
    }

    #[test]
    fn log_field_is_dps_link() {
        let mut r = rec();
        r.boss_name = Some("Decima".into());
        r.success = Some(true);
        r.url = Some("https://dps.report/abc".into());
        let e = build_discord_embed(&r);
        assert_eq!(
            field_value(&e, "Log").as_deref(),
            Some("[dps.report](https://dps.report/abc)")
        );
    }

    #[test]
    fn convergence_title_and_mode() {
        let mut r = rec();
        r.boss_name = Some("Ura, the Steamshrieker".into());
        r.success = Some(true);
        r.is_cm = Some(true);
        r.is_convergence = Some(true);
        let e = build_discord_embed(&r);
        assert!(e["title"]
            .as_str()
            .unwrap()
            .contains("Janthir Wild CM Convergences"));
        assert_eq!(field_value(&e, "Mode").as_deref(), Some("Challenge Mode"));
    }

    #[test]
    fn boss_display_name_mapped() {
        let mut r = rec();
        r.boss_name = Some("templeoffebe".into());
        r.success = Some(true);
        let e = build_discord_embed(&r);
        assert_eq!(e["title"], "Temple of Febe");
    }

    // ─── webhook_matches (Phase 2A routing) ──────────────────────────────────

    fn empty_filters() -> crate::config::WebhookFilters {
        crate::config::WebhookFilters::default()
    }

    #[test]
    fn empty_filters_match_everything() {
        let mut r = rec();
        r.boss_name = Some("Ura, the Steamshrieker".into());
        r.success = Some(false);
        assert!(webhook_matches(&empty_filters(), &r));
    }

    #[test]
    fn raid_only_webhook_skips_strike() {
        let mut f = empty_filters();
        f.kinds = vec![crate::config::EncounterKind::Raid];
        let mut raid = rec();
        raid.boss_name = Some("Cairn".into());
        raid.success = Some(true);
        assert!(webhook_matches(&f, &raid));
        let mut strike = rec();
        strike.boss_name = Some("Kaineng Overlook".into());
        strike.success = Some(true);
        assert!(!webhook_matches(&f, &strike));
    }

    #[test]
    fn fractal_only_webhook_matches_fractal() {
        let mut f = empty_filters();
        f.kinds = vec![crate::config::EncounterKind::Fractal];
        let mut r = rec();
        r.boss_name = Some("Arkk".into());
        r.success = Some(true);
        assert!(webhook_matches(&f, &r));
        let mut raid = rec();
        raid.boss_name = Some("Deimos".into());
        raid.success = Some(true);
        assert!(!webhook_matches(&f, &raid));
    }

    #[test]
    fn convergence_only_webhook_matches_convergence() {
        let mut f = empty_filters();
        f.kinds = vec![crate::config::EncounterKind::Convergence];
        let mut r = rec();
        r.boss_name = Some("Umbriel".into());
        r.success = Some(true);
        assert!(webhook_matches(&f, &r));
        let mut raid = rec();
        raid.boss_name = Some("Ura, the Steamshrieker".into());
        raid.num_players = Some(10);
        raid.success = Some(true);
        assert!(!webhook_matches(&f, &raid));
    }

    #[test]
    fn kill_only_webhook_skips_wipe() {
        let mut f = empty_filters();
        f.outcomes = vec![crate::config::EncounterOutcome::Kill];
        let mut kill = rec();
        kill.boss_name = Some("Greer".into());
        kill.success = Some(true);
        assert!(webhook_matches(&f, &kill));
        let mut wipe = rec();
        wipe.boss_name = Some("Greer".into());
        wipe.success = Some(false);
        assert!(!webhook_matches(&f, &wipe));
    }

    #[test]
    fn cm_only_webhook_skips_non_cm() {
        let mut f = empty_filters();
        f.only_cm = Some(true);
        let mut cm = rec();
        cm.boss_name = Some("Cerus".into());
        cm.success = Some(true);
        cm.is_cm = Some(true);
        assert!(webhook_matches(&f, &cm));
        let mut non_cm = rec();
        non_cm.boss_name = Some("Cerus".into());
        non_cm.success = Some(true);
        non_cm.is_cm = Some(false);
        assert!(!webhook_matches(&f, &non_cm));
    }

    #[test]
    fn lcm_only_webhook_matches_lcm() {
        let mut f = empty_filters();
        f.only_lcm = Some(true);
        let mut lcm = rec();
        lcm.boss_name = Some("Ura".into());
        lcm.success = Some(true);
        lcm.is_lcm = Some(true);
        assert!(webhook_matches(&f, &lcm));
        let mut non_lcm = rec();
        non_lcm.boss_name = Some("Ura".into());
        non_lcm.success = Some(true);
        non_lcm.is_lcm = Some(false);
        assert!(!webhook_matches(&f, &non_lcm));
    }

    #[test]
    fn specific_boss_filter() {
        let mut f = empty_filters();
        f.bosses = vec!["ura".into()];
        let mut ura = rec();
        ura.boss_name = Some("Ura, the Steamshrieker".into());
        ura.success = Some(true);
        assert!(webhook_matches(&f, &ura));
        let mut decima = rec();
        decima.boss_name = Some("Decima".into());
        decima.success = Some(true);
        assert!(!webhook_matches(&f, &decima));
    }

    #[test]
    fn combined_kind_and_outcome() {
        let mut f = empty_filters();
        f.kinds = vec![crate::config::EncounterKind::Raid];
        f.outcomes = vec![crate::config::EncounterOutcome::Wipe];
        let mut raid_wipe = rec();
        raid_wipe.boss_name = Some("Samarog".into());
        raid_wipe.success = Some(false);
        assert!(webhook_matches(&f, &raid_wipe));
        let mut raid_kill = rec();
        raid_kill.boss_name = Some("Samarog".into());
        raid_kill.success = Some(true);
        assert!(!webhook_matches(&f, &raid_kill));
        let mut strike_wipe = rec();
        strike_wipe.boss_name = Some("Harvest Temple".into());
        strike_wipe.success = Some(false);
        assert!(!webhook_matches(&f, &strike_wipe));
    }

    // Repro for the "stale binary dropped filters" bug: a webhook WITH filters must
    // survive the serialization path (the exact save/load path the old binary skipped).
    // We mirror how save_config round-trips: the full config JSON is deserialized, then
    // discord_webhooks is re-extracted and re-parsed into DiscordWebhook (which carries filters).
    #[test]
    fn filters_survive_config_roundtrip() {
        let json = r#"{
            "logs_directory": "D:\\ArcLogs",
            "dps_report_token": "",
            "auto_upload": true,
            "discord_webhooks": [{
                "id": "wh_x",
                "label": "Test",
                "url": "https://discord.com/api/webhooks/1/2",
                "enabled": true,
                "filters": {
                    "kinds": ["raid"],
                    "outcomes": ["kill"],
                    "only_cm": true,
                    "only_lcm": null,
                    "bosses": ["ura"]
                }
            }]
        }"#;
        // Simulate the exact re-parse the Rust backend does on reload.
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        let whs: Vec<crate::config::DiscordWebhook> =
            serde_json::from_value(v["discord_webhooks"].clone()).unwrap();
        let wh = &whs[0];
        assert_eq!(wh.filters.kinds, vec![crate::config::EncounterKind::Raid]);
        assert_eq!(
            wh.filters.outcomes,
            vec![crate::config::EncounterOutcome::Kill]
        );
        assert_eq!(wh.filters.only_cm, Some(true));
        assert_eq!(wh.filters.bosses, vec![String::from("ura")]);
        // And the routing guard must now reject a strike kill on a raid-only webhook.
        let mut strike_kill = rec();
        strike_kill.boss_name = Some("Harvest Temple".into());
        strike_kill.success = Some(true);
        assert!(!webhook_matches(&wh.filters, &strike_kill));
    }

    #[test]
    fn build_webhook_payload_includes_mention_when_set() {
        let mut r = rec();
        r.boss_name = Some("Ura".into());
        r.success = Some(true);
        let with = build_webhook_payload(&r, Some("<@&1234567890>"));
        assert_eq!(with["content"], "<@&1234567890>");
        assert!(with["embeds"].is_array());
        // Empty/None mention => no `content` key, only embeds.
        let without = build_webhook_payload(&r, None);
        assert!(without.get("content").is_none());
        assert!(without["embeds"].is_array());
        let empty = build_webhook_payload(&r, Some("   "));
        assert!(empty.get("content").is_none());
    }

    // ─── Phase A: webhook outage-recovery queue ───────────────────────────────

    fn wh() -> DiscordWebhook {
        DiscordWebhook {
            id: "wh_test".into(),
            label: "Test".into(),
            url: "https://discord.com/api/webhooks/ignored".into(),
            enabled: true,
            filters: Default::default(),
            mention_roles: Vec::new(),
            thread_id: None,
            mention: None,
        }
    }

    #[test]
    fn webhook_recovery_queue_enqueues_and_dedupes() {
        // The recovery queue is process-global; snapshot + clear so the test is hermetic.
        let q = crate::uploader::WEBHOOK_RECOVERY.get_or_init(|| std::sync::Mutex::new(Vec::new()));
        q.lock().unwrap().clear();

        let w = wh();
        let mut rec = rec();
        rec.file_name = "boss_one.zevtc".into();
        rec.success = Some(true);
        rec.boss_name = Some("Ura".into());

        // Enqueue the same webhook twice for the same file — should dedupe to ONE entry.
        crate::uploader::enqueue_webhook_recovery(None, "boss_one.zevtc", &w, &rec);
        crate::uploader::enqueue_webhook_recovery(None, "boss_one.zevtc", &w, &rec);
        assert_eq!(
            q.lock().unwrap().len(),
            1,
            "duplicate (file, webhook) must not stack"
        );

        // A different webhook for the same file should add a second entry.
        let mut w2 = wh();
        w2.id = "wh_two".into();
        crate::uploader::enqueue_webhook_recovery(None, "boss_one.zevtc", &w2, &rec);
        assert_eq!(
            q.lock().unwrap().len(),
            2,
            "distinct webhook should enqueue separately"
        );

        q.lock().unwrap().clear();
    }

    #[test]
    fn queue_webhooks_for_recovery_skips_disabled_and_non_matching() {
        let q = crate::uploader::WEBHOOK_RECOVERY.get_or_init(|| std::sync::Mutex::new(Vec::new()));
        q.lock().unwrap().clear();

        // Webhook A: enabled, no filters (matches everything).
        let mut a = wh();
        a.id = "wh_a".into();
        // Webhook B: disabled -> must be skipped.
        let mut b = wh();
        b.id = "wh_b".into();
        b.enabled = false;
        // Webhook C: enabled but filters to a boss that doesn't match this record.
        let mut c = wh();
        c.id = "wh_c".into();
        c.filters = crate::config::WebhookFilters {
            bosses: vec!["greer".into()],
            ..Default::default()
        };

        let mut cfg = crate::config::AppConfig::default();
        cfg.discord_webhooks = vec![a, b, c];

        let mut rec = rec();
        rec.file_name = "some_log.zevtc".into();
        rec.success = Some(true);
        rec.boss_name = Some("Ura".into()); // only matches A

        // Replicate the exact gate queue_webhooks_for_recovery uses, enqueueing only
        // what would actually be queued (disabled + non-matching are skipped).
        for w in &cfg.discord_webhooks {
            if !w.enabled || w.url.trim().is_empty() {
                continue;
            }
            if !crate::uploader::webhook_matches(&w.filters, &rec) {
                continue;
            }
            crate::uploader::enqueue_webhook_recovery(None, &rec.file_name, w, &rec);
        }
        let entries = q.lock().unwrap();
        assert_eq!(
            entries.len(),
            1,
            "only the matching, enabled webhook should queue"
        );
        assert_eq!(entries[0].webhook_id, "wh_a");
        drop(entries);
        q.lock().unwrap().clear();
    }

    // ─── Phase C: webhook delivery retry/backoff ─────────────────────────

    #[tokio::test]
    async fn webhook_retry_succeeds_after_transient_5xx() {
        // Spin up a local mock that fails with 503 twice, then 204s on the 3rd try.
        // Confirms `send_discord_with_retry` rides out transient Discord 5xx.
        use std::sync::atomic::{AtomicUsize, Ordering as O};
        use std::sync::Arc as A;
        use tokio::io::AsyncWriteExt;
        let tries = A::new(AtomicUsize::new(0));
        let tries_c = tries.clone();
        let srv = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = srv.local_addr().unwrap();
        tauri::async_runtime::spawn(async move {
            loop {
                let (mut s, _) = match srv.accept().await {
                    Ok(v) => v,
                    Err(_) => break,
                };
                let mut buf = [0u8; 4096];
                let _ = tokio::io::AsyncReadExt::read(&mut s, &mut buf).await;
                let n = tries_c.fetch_add(1, O::SeqCst) + 1;
                let body = if n < 3 {
                    "HTTP/1.1 503 Service Unavailable
\nContent-Length: 0
\n
\n"
                } else {
                    "HTTP/1.1 204 No Content
\nContent-Length: 0
\n
\n"
                };
                let _ = tokio::io::AsyncWriteExt::write_all(&mut s, body.as_bytes()).await;
                let _ = s.flush().await;
            }
        });

        let client = reqwest::Client::new();
        let url = format!("http://{addr}");
        let mut rec = rec();
        rec.success = Some(true);
        rec.boss_name = Some("Ura".into());
        let delivered = send_discord_with_retry(&client, &url, &rec, None, None).await;
        assert!(delivered, "retry must succeed once the 5xx clears");
        assert_eq!(
            tries.load(O::SeqCst),
            3,
            "should have retried exactly 3 times"
        );
    }

    // ─── Phase A1: webhook recovery queue is persisted (survives restart) ─────

    #[test]
    fn webhook_recovery_item_serializes_roundtrip() {
        // A1 relies on the queue being written to webhook_queue.jsonl as JSON and
        // re-read on launch. This proves the on-disk format survives a round-trip.
        let item = WebhookRecoveryItem {
            file_name: "boss_one.zevtc".into(),
            webhook_id: "wh_a".into(),
            record: rec(),
            mention: Some("<@&123>".into()),
        };
        let json = serde_json::to_string(&item).expect("serialize");
        let back: WebhookRecoveryItem =
            serde_json::from_str(&json).expect("deserialize round-trip");
        assert_eq!(back.file_name, item.file_name);
        assert_eq!(back.webhook_id, item.webhook_id);
        assert_eq!(back.mention, item.mention);
        assert_eq!(back.record.boss_name, item.record.boss_name);
    }

    // ─── Phase A2: resend path clears the queue after draining ───────────────

    #[test]
    fn resend_clears_recovery_queue() {
        // Simulate the state resend_failed_webhooks starts from: items queued.
        // After a drain (and A1 persistence delete) the in-memory queue must be empty.
        let q = crate::uploader::WEBHOOK_RECOVERY.get_or_init(|| std::sync::Mutex::new(Vec::new()));
        q.lock().unwrap().clear();
        let w = wh();
        crate::uploader::enqueue_webhook_recovery(None, "boss_one.zevtc", &w, &rec());
        assert_eq!(q.lock().unwrap().len(), 1, "item should be queued");
        // Mimic the drain: snapshot + clear (what drain_webhook_recovery_on_recovery does).
        let snapshot = q.lock().unwrap().drain(..).collect::<Vec<_>>();
        assert_eq!(snapshot.len(), 1, "drain must return the queued item");
        assert!(q.lock().unwrap().is_empty(), "queue emptied after drain");
    }
}

async fn fetch_boss_meta(
    client: &reqwest::Client,
    permalink: &str,
) -> (Option<String>, Option<String>) {
    let url = format!("https://dps.report/getJson?permalink={}", permalink);
    let resp = client
        .get(&url)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .ok();
    let resp = match resp {
        Some(r) if r.status().is_success() => r,
        _ => return (None, None),
    };
    let json: Value = match resp.json().await {
        Ok(j) => j,
        Err(_) => return (None, None),
    };
    let icon = json
        .get("fightIcon")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let name = json
        .get("fightName")
        .and_then(|v| v.as_str())
        .or_else(|| json.get("name").and_then(|v| v.as_str()))
        .map(|s| s.to_string());
    (icon, name)
}

/// Harvest Temple "Dragon Council" HP, read from dps.report's `getJson`.
///
/// The combat log itself carries no per-dragon HP (the EVTC only tracks generic
/// Void trash) — dps.report models each elder dragon as a *phase*. We fetch the
/// same getJson we already hit for `fightIcon`/`fightName`, run the pure
/// `dragon_phase_state` mapper, and return the council (or `None` for any other
/// encounter). Offline / non-Harvest ⇒ `None`, so the caller keeps the
/// single-boss HP path.
async fn fetch_dragon_phases(
    client: &reqwest::Client,
    permalink: &str,
) -> Option<Vec<crate::evtc_parser::DragonHp>> {
    let url = format!("https://dps.report/getJson?permalink={}", permalink);
    let resp = match client
        .get(&url)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .ok()
    {
        Some(r) if r.status().is_success() => r,
        _ => return None,
    };
    let json: Value = match resp.json().await {
        Ok(j) => j,
        Err(_) => return None,
    };
    crate::evtc_parser::dragon_phase_state(&json)
}

/// Fetches the full Harvest Temple timeline (dragon + interphases) from
/// dps.report's `getJson` `phases[]`. Network wrapper around
/// `crate::evtc_parser::dragon_phase_full_with_adds`. Returns `None` for non-Dragonvoid
/// logs (no dragon phases) so the single-boss HP path is used instead.
async fn fetch_dragon_timeline(
    client: &reqwest::Client,
    permalink: &str,
    success: bool,
) -> Option<Vec<crate::evtc_parser::DragonPhase>> {
    let url = format!("https://dps.report/getJson?permalink={}", permalink);
    let resp = match client
        .get(&url)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .ok()
    {
        Some(r) if r.status().is_success() => r,
        _ => return None,
    };
    let json: Value = match resp.json().await {
        Ok(j) => j,
        Err(_) => return None,
    };
    crate::evtc_parser::dragon_phase_full_with_adds(&json, success, None)
}

static BACKFILL_PAUSED: AtomicBool = AtomicBool::new(false);
static BACKFILL_CANCELLED: AtomicBool = AtomicBool::new(false);
static BACKFILL_RUNNING: AtomicBool = AtomicBool::new(false);
static BACKFILL_PROCESSED: AtomicUsize = AtomicUsize::new(0);
static BACKFILL_TOTAL: AtomicUsize = AtomicUsize::new(0);
static BACKFILL_SUCCESS_COUNT: AtomicUsize = AtomicUsize::new(0);

struct BackfillGuard;
impl Drop for BackfillGuard {
    fn drop(&mut self) {
        BACKFILL_RUNNING.store(false, Ordering::Relaxed);
    }
}

#[derive(Clone, serde::Serialize)]
pub struct BackfillStatus {
    pub is_running: bool,
    pub is_paused: bool,
    pub processed: usize,
    pub total: usize,
    pub success: usize,
}

#[tauri::command]
/// Return the current DPS backfill status (idle/running/paused + progress).
pub fn get_backfill_status() -> BackfillStatus {
    BackfillStatus {
        is_running: BACKFILL_RUNNING.load(Ordering::Relaxed),
        is_paused: BACKFILL_PAUSED.load(Ordering::Relaxed),
        processed: BACKFILL_PROCESSED.load(Ordering::Relaxed),
        total: BACKFILL_TOTAL.load(Ordering::Relaxed),
        success: BACKFILL_SUCCESS_COUNT.load(Ordering::Relaxed),
    }
}

#[tauri::command]
/// Pause the DPS backfill process.
pub fn pause_backfill() {
    BACKFILL_PAUSED.store(true, Ordering::Relaxed);
}

#[tauri::command]
/// Resume the DPS backfill process.
pub fn resume_backfill() {
    BACKFILL_PAUSED.store(false, Ordering::Relaxed);
}

#[tauri::command]
/// Cancel the DPS backfill process.
pub fn cancel_backfill() {
    BACKFILL_CANCELLED.store(true, Ordering::Relaxed);
}

#[derive(Clone, serde::Serialize)]
struct BackfillProgress {
    processed: usize,
    total: usize,
    success: usize,
}

/// Progress for the launch-time CM/LCM Mode-flag self-heal. Mirrors BackfillProgress
/// but carries the boss currently being repaired so the UI can show it live.
#[derive(Clone, serde::Serialize)]
struct RepairProgress {
    processed: usize,
    total: usize,
    fixed: usize,
    current_boss: String,
    done: bool,
}

#[tauri::command]
/// Re-import DPS data to Wingman for all history records that are missing it.
pub async fn backfill_dps_history(app: AppHandle) -> Result<usize, String> {
    if BACKFILL_RUNNING.swap(true, Ordering::Relaxed) {
        return Err("Backfill is already running".to_string());
    }
    let _guard = BackfillGuard;

    BACKFILL_CANCELLED.store(false, Ordering::Relaxed);
    BACKFILL_PAUSED.store(false, Ordering::Relaxed);
    BACKFILL_PROCESSED.store(0, Ordering::Relaxed);
    BACKFILL_TOTAL.store(0, Ordering::Relaxed);
    BACKFILL_SUCCESS_COUNT.store(0, Ordering::Relaxed);

    let snapshot = crate::config::load_history(&app);
    if snapshot.is_empty() {
        return Ok(0);
    }

    // Filter logs that actually need backfilling
    let mut targets = Vec::new();
    for rec in snapshot.iter() {
        // Skip story/Convergence/WvW logs — dps.report returns 403 for story and
        // Convergence getJson, and WvW has no meaningful target DPS.
        if rec.is_story == Some(true)
            || rec.is_wvw == Some(true)
            || rec.is_convergence == Some(true)
        {
            continue;
        }

        let needs_backfill = rec
            .players
            .as_ref()
            .map(|players| players.is_empty() || players.iter().all(|p| p.dps.is_none()))
            .unwrap_or(true);

        if needs_backfill && rec.url.is_some() {
            targets.push(rec.clone());
        }
    }

    let total = targets.len();
    BACKFILL_TOTAL.store(total, Ordering::Relaxed);
    if total == 0 {
        return Ok(0);
    }

    let client = stats_client();
    let mut updates: std::collections::HashMap<String, UploadRecord> =
        std::collections::HashMap::new();
    let mut updated_count = 0;

    for (idx, rec) in targets.iter().enumerate() {
        // ─── Loop state checks ───
        while BACKFILL_PAUSED.load(Ordering::Relaxed) {
            if BACKFILL_CANCELLED.load(Ordering::Relaxed) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }

        if BACKFILL_CANCELLED.load(Ordering::Relaxed) {
            break;
        }

        let permalink = rec.url.as_ref().unwrap();

        // 1. Try local disk/memory cache first
        let json_opt = raw_cache_get(&app, permalink);

        // 2. Fallback: fetch directly from dps.report if uncached
        let json = match json_opt {
            Some(j) => Some(j),
            None => {
                let url = format!("https://dps.report/getJson?permalink={}", permalink);
                let mut fetched: Option<Value> = None;
                let mut attempts = 0;
                while attempts < 3 {
                    // Introduce a tiny sleep between API requests to avoid overloading dps.report
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                    if let Ok(resp) = client.get(&url).send().await {
                        let status = resp.status();
                        if status.is_success() {
                            if let Ok(val) = resp.json::<Value>().await {
                                // Populate local cache immediately upon successful retrieval
                                raw_cache_put(&app, permalink.clone(), val.clone());
                                fetched = Some(val);
                                break;
                            }
                        } else if status.as_u16() == 429 {
                            eprintln!("[backfill] Hit rate limit (429) for {}, backing off 3s (attempt {}/3)...", permalink, attempts + 1);
                            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                            attempts += 1;
                            continue;
                        }
                    }
                    break;
                }
                fetched
            }
        };

        if let Some(json_data) = json {
            let api_players = extract_api_roles(&json_data);
            if !api_players.is_empty() {
                let mut record_copy = rec.clone();
                if let Some(local_players) = record_copy.players.clone() {
                    let merged = merge_roles(local_players, &api_players);
                    record_copy.players = Some(merged);
                } else {
                    record_copy.players = Some(api_players);
                    record_copy.num_players =
                        Some(record_copy.players.as_ref().unwrap().len() as u32);
                }
                updates.insert(rec.file_path.clone(), record_copy);
                updated_count += 1;
            }
        }

        BACKFILL_PROCESSED.store(idx + 1, Ordering::Relaxed);
        BACKFILL_SUCCESS_COUNT.store(updated_count, Ordering::Relaxed);

        // Emit progress update event to Svelte frontend
        let _ = app.emit(
            "backfill_progress",
            BackfillProgress {
                processed: idx + 1,
                total,
                success: updated_count,
            },
        );

        // Save batch updates periodically every 10 records to persist progress immediately
        if updates.len() >= 10 {
            if let Err(e) = crate::config::merge_history_updates(&app, &updates) {
                eprintln!("[backfill] Failed to save batch updates to disk: {}", e);
            }
            updates.clear();
        }
    }

    if !updates.is_empty() {
        if let Err(e) = crate::config::merge_history_updates(&app, &updates) {
            eprintln!("[backfill] Failed to save final updates to disk: {}", e);
        }
    }

    let _ = app.emit("backfill_complete", updated_count);
        Ok(updated_count)
    }

    #[cfg(test)]
    mod backup_tests {
        use super::backup_sqlite_file;
use rusqlite::Connection;
                use std::path::PathBuf;
                use std::time::{SystemTime, UNIX_EPOCH};

        fn test_dir(_name: &str) -> PathBuf {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "pp-backup-test-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        #[test]
        fn backup_includes_wal_and_passes_integrity_check() {
            let dir = test_dir("wal");
            let src = dir.join("history.db");
            let keeper = Connection::open(&src).unwrap();
            keeper
                .execute_batch(
                    "PRAGMA journal_mode=WAL;
                     CREATE TABLE history(id INTEGER PRIMARY KEY, value TEXT NOT NULL);
                     INSERT INTO history(value) VALUES ('one');
                     INSERT INTO history(value) VALUES ('two');",
                )
                .unwrap();

            // Keep the source connection open so the rows can still be in the WAL.
            let dest = dir.join("backup.db");
            backup_sqlite_file(&src, &dest).unwrap();

            let check = Connection::open(&dest).unwrap();
            let count: i64 = check
                .query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 2);

            let integrity: String = check
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .unwrap();
            assert_eq!(integrity, "ok");

            drop(keeper);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

#[cfg(test)]
mod cached_cm_repair_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cached_cm_repair_applies_false_cm_eligible_from_ei_true() {
        let mut rec = UploadRecord::default();
        rec.boss_name = Some("MAMA".into());
        rec.file_path = "C:/logs/mama.zevtc".into();
        rec.is_cm = Some(false);
        let ei = json!({
            "isCM": true,
            "phases": [{"name": "Full Fight", "phaseType": "Encounter"}]
        });
        assert!(cached_cm_repair_applies(&rec, &ei));
    }

    #[test]
        fn cached_cm_repair_ignores_true_and_non_cm_eligible() {
            let mut rec = UploadRecord::default();
            rec.boss_name = Some("MAMA".into());
            rec.file_path = "C:/logs/mama.zevtc".into();
            rec.is_cm = Some(true);
            let ei = json!({"isCM": true});
            assert!(!cached_cm_repair_applies(&rec, &ei));

            rec.is_cm = Some(false);
            rec.boss_name = Some("Boneskinner".into());
            assert!(!cached_cm_repair_applies(&rec, &ei));
        }

        #[test]
        fn fractal_cm_repair_pending_requires_unverified_fractal_false() {
            let mut rec = UploadRecord::default();
            rec.boss_name = Some("MAMA".into());
            rec.file_path = "C:/logs/mama.zevtc".into();
            rec.url = Some("https://dps.report/CGlh-20261226-001720_mama".into());
            rec.is_cm = Some(false);
            assert!(fractal_cm_repair_pending(&rec));

            rec.cm_source = Some("ei".into());
            assert!(!fractal_cm_repair_pending(&rec));

            rec.cm_source = Some("dps.report".into());
            assert!(!fractal_cm_repair_pending(&rec));

            rec.cm_source = None;
            rec.boss_name = Some("Boneskinner".into());
            assert!(!fractal_cm_repair_pending(&rec));

            rec.boss_name = Some("MAMA".into());
            rec.is_cm = Some(true);
            assert!(!fractal_cm_repair_pending(&rec));

            rec.is_cm = Some(false);
            rec.url = None;
            assert!(!fractal_cm_repair_pending(&rec));
        }

        #[test]
        fn fractal_cm_mode_reads_ei_true_and_false() {
            let rec = UploadRecord {
                boss_name: Some("MAMA".into()),
                ..Default::default()
            };
            assert_eq!(fractal_cm_mode(&rec, &json!({"isCM": true})), Some(true));
            assert_eq!(fractal_cm_mode(&rec, &json!({"isCM": false})), Some(false));
            assert_eq!(fractal_cm_mode(&rec, &json!({"isLegendaryCM": true})), None);
        }

        #[test]
        fn apply_fractal_cm_mode_sets_true_or_verifies_false() {
            let mut rec = UploadRecord::default();
            rec.boss_name = Some("MAMA".into());
            rec.is_cm = Some(false);
            assert!(apply_fractal_cm_mode(&mut rec, true, "ei"));
            assert_eq!(rec.is_cm, Some(true));
            assert_eq!(rec.cm_source.as_deref(), Some("ei"));
            assert_eq!(rec.cm_verified, Some(true));

            let mut normal = UploadRecord::default();
            normal.boss_name = Some("MAMA".into());
            normal.is_cm = Some(false);
            assert!(!apply_fractal_cm_mode(&mut normal, false, "dps.report"));
            assert_eq!(normal.is_cm, Some(false));
            assert_eq!(normal.cm_source.as_deref(), Some("dps.report"));
            assert_eq!(normal.cm_verified, Some(true));
        }
    }
