// Portal Protocol - Log Uploader & Log Manager Suite
// Copyright (C) 2026 Mestiak
// Licensed under MIT License

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use tauri::AppHandle;
use tauri::Manager;

use crate::history_filter::{row_to_upload_record, HISTORY_COLUMNS};
use crate::history_repo;

/// Process-wide guard for history.json read-modify-write sequences.
///
/// ~10 call sites (Tauri command handlers in lib.rs + upload tasks in uploader.rs)
/// each do `load_history() -> mutate -> save_history()`. They run as *separate*
/// concurrent tokio tasks, so two of them can read the same snapshot, mutate
/// independently, and the second `save_history` clobbers the first's change — a
/// classic lost-update race. This Mutex serializes the whole RMW so a concurrent
/// upload's status write can never drop a Wingman-rank edit (or vice-versa).
///
/// It lives here (not in AppState) because uploader.rs tasks don't hold an
/// AppState reference — both call sites grab the same global lock.
static HISTORY_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();

fn history_lock() -> &'static std::sync::Mutex<()> {
    HISTORY_LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

/// Open the History DB when it exists, or `None` on pre-migration installs.
fn open_history_db_if_present(app: &AppHandle) -> Result<Option<rusqlite::Connection>, String> {
    if !crate::db::db_exists(app) {
        return Ok(None);
    }
    Ok(Some(crate::db::open_db(app)?))
}

/// Run a single-row/batch History write under `HISTORY_LOCK`.
///
/// Returns `Ok(None)` when there is no History DB so the caller can use the
/// legacy full-history fallback. Returns `Ok(Some(changed))` after committing
/// the targeted write. The lock is held for the whole transaction so a
/// concurrent `with_history_mut` cannot interleave a full rebuild.
pub(crate) fn with_history_db<F>(app: &AppHandle, f: F) -> Result<Option<bool>, String>
where
    F: FnOnce(&mut rusqlite::Connection) -> Result<bool, rusqlite::Error>,
{
    let value: Option<bool> = with_history_db_opt(app, f)?;
    Ok(value)
}

/// Like [`with_history_db`], but returns the closure's own value so callers can
/// read a row or compute more than a boolean. `Ok(None)` still means "no History
/// DB"; `Ok(Some(value))` means the DB exists, including `Some(None)` for a
/// lookup that found no row.
pub(crate) fn with_history_db_opt<T, F>(
    app: &AppHandle,
    f: F,
) -> Result<Option<T>, String>
where
    F: FnOnce(&mut rusqlite::Connection) -> Result<T, rusqlite::Error>,
{
    let _guard = history_lock()
        .lock()
        .map_err(|_| "history lock poisoned".to_string())?;
    let Some(mut conn) = open_history_db_if_present(app)? else {
        return Ok(None);
    };
    let value = f(&mut conn).map_err(|e| e.to_string())?;
    Ok(Some(value))
}

/// Run `f` on a freshly-loaded history, then persist the (mutated) result — all
/// under HISTORY_LOCK so no other task can interleave its own RMW. `f` returns
/// `false` to skip the save (e.g. when the target record wasn't found).
pub fn with_history_mut<F>(app: &AppHandle, f: F) -> Result<(), String>
where
    F: FnOnce(&mut Vec<crate::uploader::UploadRecord>) -> bool,
{
    let _guard = history_lock()
        .lock()
        .map_err(|_| "history lock poisoned".to_string())?;
    let mut history = load_history(app);
    if f(&mut history) {
        save_history(app, &history)?;
    }
    Ok(())
}

/// Atomically write `contents` to `path`: write to a sibling `.tmp` file, flush+fsync,
/// then rename over the target. `std::fs::rename` on Windows uses MoveFileExW with
/// MOVEFILE_REPLACE_EXISTING, so the swap is atomic — a crash mid-write leaves EITHER
/// the old file intact OR the new one, never a half-written/truncated JSON. Prevents
/// history.json/config.json corruption if the app is killed during a save.
pub fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let tmp = path.with_extension(format!(
        "tmp.{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    {
        let mut f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(contents).map_err(|e| e.to_string())?;
        f.flush().map_err(|e| e.to_string())?;
        let _ = f.sync_all();
    }
    // Antivirus programs / search indexers on Windows frequently lock newly created
    // temp files for scanning, causing `fs::rename` to fail with sharing violations.
    // Try up to 5 times with a 50ms delay to let any scanning/indexing finish.
    let mut attempts = 0;
    loop {
        match fs::rename(&tmp, path) {
            Ok(_) => break,
            Err(e) => {
                attempts += 1;
                if attempts >= 5 {
                    let _ = fs::remove_file(&tmp);
                    return Err(format!(
                        "Failed to rename tmp file to destination after 5 attempts: {}",
                        e
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedSubFolder {
    pub id: String,
    pub name: String,
    pub color: String,
    pub logs: Vec<crate::uploader::UploadRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedSession {
    pub id: String,
    pub name: String,
    pub color: String,
    pub logs: Vec<crate::uploader::UploadRecord>,
    #[serde(default)]
    pub subfolders: Option<Vec<SavedSubFolder>>,
}

/// A single slot in a planned squad composition (Squad Planner tab).
/// camelCase on-disk to match the TS model (professionId / eliteSpecId / playerName).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SquadPlanSlot {
    pub id: String,
    #[serde(default)]
    pub profession_id: Option<u32>,
    #[serde(default)]
    pub elite_spec_id: Option<u32>,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub player_name: Option<String>,
}

/// A GW2 subgroup (always 5 slots in the planner UI).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SquadPlanSubgroup {
    pub id: String,
    pub slots: Vec<SquadPlanSlot>,
}

/// A saved squad composition (Squad Planner tab). Folders carry `children`;
/// rosters carry `subgroups`. camelCase on-disk to match the TS model.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SquadPlan {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: String, // "folder" | "roster"
    #[serde(default)]
    pub encounter_tag: Option<String>,
    #[serde(default)]
    pub banner: Option<String>,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub accent: Option<String>,
    pub subgroups: Vec<SquadPlanSubgroup>,
    #[serde(default)]
    pub children: Vec<SquadPlan>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub logs_directory: String,
    #[serde(default)]
    pub dps_report_token: String,
    /// Legacy single webhook URL (kept for backward-compatible loading only).
    /// New UI writes to `discord_webhooks`; this is migrated into that list on load.
    #[serde(default)]
    pub discord_webhook: String,
    /// All configured Discord webhooks. Each posts (independently) on upload.
    #[serde(default)]
    pub discord_webhooks: Vec<DiscordWebhook>,
    #[serde(default)]
    pub auto_upload: bool,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
        pub sound_notifications: bool,
        #[serde(default = "default_upload_sound_id")]
        pub upload_sound_id: String,
        #[serde(default = "default_upload_sound_volume")]
        pub upload_sound_volume: u8,
        #[serde(default)]
        pub upload_custom_sound_path: Option<String>,
        #[serde(default)]
        pub desktop_notifications: bool,
    #[serde(default)]
    pub sessions: Vec<SavedSession>,
    #[serde(default)]
    pub wingman_enabled: bool,
    #[serde(default)]
    pub wingman_account: String,
    #[serde(default)]
    pub wingman_accounts: Vec<String>,
    #[serde(default)]
    pub vloxx_lcm_repair_done: bool,
    /// Mode-flag backfill progress. The safe/local pass runs once; the EI pass
    /// is manual/batched and only runs when the user asks for it.
    #[serde(default)]
    pub mode_backfill_defaults_done: bool,
    #[serde(default)]
    pub mode_backfill_ei_done: bool,
    /// When false (default), WvW logs (arcdps boss_id == 1) are never read or
    /// detected — the app stays PvE-focused. When true, WvW logs appear as their
    /// own "World vs World" group, excluded from Wingman uploads.
    #[serde(default)]
    pub wvw_enabled: bool,
    /// Max uploads processed concurrently. 0 = unbounded.
    #[serde(default)]
    pub max_concurrent_uploads: usize,
    /// Whether the upload queue is paused (persisted across restarts).
    #[serde(default)]
    pub upload_paused: bool,
    /// Wait this many ms after a .evtc/.zevtc write settles before reading it,
    /// debouncing against ArcDPS partial writes. Default 500 (legacy behaviour).
    #[serde(default = "default_stability_delay")]
    pub watch_stability_delay_ms: u64,
    /// Interval in ms between directory scans when auto-upload is watching a folder.
    /// Default 5000 (5 s). Lowering this increases the rate at which background
    /// file touches (AV, indexing, arcdps internals) re-queue already-processed
    /// logs; raising it reduces responsiveness to genuine new logs. Floor 100 ms
    /// enforced on the watcher side.
    #[serde(default = "default_watch_poll_interval_ms")]
    pub watch_poll_interval_ms: u64,
    /// Retries for transient dps.report failures (5xx / network). Total attempts
    /// = 1 (initial) + max_upload_retries. Default 3 (was hardcoded 2).
    #[serde(default = "default_upload_retries")]
    pub max_upload_retries: u32,
    /// Skip logs shorter than this many seconds (instant wipes / fast /gg).
    /// 0 = disabled (never skip on duration).
    #[serde(default)]
    pub min_log_seconds: f64,
    /// Max number of parsed EI JSON cache files kept on disk. Oldest are evicted
    /// beyond this. Bounds disk growth from local re-parsing. Stats payloads have
    /// their own log-based limit (`stats_cache_max_logs`). 0 = unbounded.
    #[serde(default = "default_log_cache_max_files")]
    pub log_cache_max_files: usize,
    /// Max number of logs with a compact Stats cache kept on disk. Oldest
    /// caches are evicted beyond this when a new log is parsed/Stats-opened.
    /// Counts logs, not cache files. 0 = unbounded (keep every cache).
    #[serde(default = "default_stats_cache_max_logs")]
    pub stats_cache_max_logs: usize,
    /// Max number of cached EI HTML report files kept on disk (the
    /// "EI HTML Report Cache" in Settings). Oldest are evicted beyond
    /// this. Bounds disk growth from the View Report button's cache.
    /// 0 = unbounded.
    #[serde(default = "default_html_cache_max_files")]
    pub html_cache_max_files: usize,
    /// Disable UI animations (accessibility / low-end).
    #[serde(default)]
    pub reduce_motion: bool,
    /// Start minimized to the system tray (window hidden until summoned).
    #[serde(default)]
    pub hide_on_startup: bool,
    /// UI accent color hex (no leading #). Drives --accent / --accent-h CSS vars.
    #[serde(default)]
    pub accent: String,
    /// Fallback to dps.report's backup domain `b.dps.report` when the primary is
    /// confirmed down. ON by default; when off, an outage parks logs as On Hold
    /// instead of routing to the backup.
    #[serde(default = "default_use_backup_dps")]
    pub use_backup_dps: bool,
    /// Compact UI mode (tighter card density, smaller fonts).
    #[serde(default)]
    pub compact_mode: bool,
    /// Selected UI font theme option
    #[serde(default = "default_app_font")]
    pub app_font: String,
    /// Whether the left sidebar is open. Persisted so restart restores the user's choice.
    #[serde(default = "default_sidebar_open")]
    pub app_sidebar_open: bool,
    /// Configured GW2 API accounts for tracking clears.
    #[serde(default)]
    pub gw2_accounts: Vec<Gw2Account>,
    /// Saved squad compositions from the Squad Planner tab.
    #[serde(default)]
    pub squad_plans: Vec<SquadPlan>,
}

fn default_app_font() -> String {
    "outfit".to_string()
}

fn default_upload_sound_id() -> String {
    "chime".to_string()
}

fn default_upload_sound_volume() -> u8 {
    70
}

/// Default log-cache retention (matches the old hard-coded cap).
fn default_log_cache_max_files() -> usize {
    50
}

/// Default compact Stats cache retention: one cache per log, capped by count.
fn default_stats_cache_max_logs() -> usize {
    50
}

/// Default HTML report cache retention. HTML files are large (~4 MB each),
/// so 50 is a reasonable balance of history vs. disk usage.
fn default_html_cache_max_files() -> usize {
    50
}

fn default_sidebar_open() -> bool {
    true
}

/// A Guild Wars 2 account API key record.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Gw2Account {
    pub name: String,
    pub api_key: String,
}

/// A single Discord incoming webhook (Phase 0: multi-webhook support).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiscordWebhook {
    pub id: String,
    /// User-facing label shown in the settings list (e.g. "Raid kills").
    #[serde(default)]
    pub label: String,
    pub url: String,
    /// When false, this webhook is skipped on upload.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Routing filters (Phase 2A). An empty `filters` means "post everything".
    /// When non-empty, ALL set filters must match for the log to post here.
    /// `outcomes` is OR'd internally (kill OR wipe OR both).
    #[serde(default)]
    pub filters: WebhookFilters,
    /// Structured role pings (Tier D). Each entry is a friendly `label` plus a
    /// Discord `token` (e.g. `<@&ROLEID>`, `<@USERID>`, `@everyone`, `@here`, or
    /// raw text). All non-empty tokens are joined (space-separated) into the
    /// post `content` so Discord renders every ping. Empty = no mention.
    #[serde(default)]
    pub mention_roles: Vec<WebhookRole>,
    /// Legacy single mention string (Phase 2B). Retained ONLY for backward-compatible
    /// loading: if a stored webhook has `mention` set but no `mention_roles`, it is
    /// migrated into one `WebhookRole` on load (see `load_config`). New UI writes
    /// `mention_roles`; this field is ignored on read once migrated.
    #[serde(default)]
    pub mention: Option<String>,
    /// Optional Discord thread id (phase 2C: thread targeting). When set, the
    /// post is appended with `?thread_id=<id>` so it lands inside that thread
    /// instead of the channel root. `None`/empty = post to channel root.
    #[serde(default)]
    pub thread_id: Option<String>,
}

/// A single named Discord ping (Tier D). `label` is the user's friendly name
/// (e.g. "Raid pings"); `token` is the raw Discord token that becomes `content`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct WebhookRole {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub token: String,
}

/// Per-webhook routing filters (Phase 2A). Each populated field narrows the
/// set of logs this webhook receives. `None` = no constraint on that axis.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebhookFilters {
    /// Limit to specific encounter kinds. None | empty = any kind.
    #[serde(default)]
    pub kinds: Vec<EncounterKind>,
    /// Limit to outcomes. None | empty = any outcome (wipe or kill).
    #[serde(default)]
    pub outcomes: Vec<EncounterOutcome>,
    /// Only CM runs (true), only non-CM (false), or any (None).
    #[serde(default)]
    pub only_cm: Option<bool>,
    /// Only LCM runs (true), or any (None).
    #[serde(default)]
    pub only_lcm: Option<bool>,
    /// Only post these exact boss names (cleaned form, e.g. "ura").
    /// None | empty = any boss.
    #[serde(default)]
    pub bosses: Vec<String>,
}

/// High-level GW2 encounter category, derived from the same signals the app
/// already uses for embeds (raid/strike/fractal/convergence/golem).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncounterKind {
    Raid,
    Strike,
    Fractal,
    Convergence,
    /// Kitty Golem (Special Forces Training Area) — benchmark/dummy logs.
    Golem,
    /// World vs World encounter.
    Wvw,
}

/// Upload outcome for routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncounterOutcome {
    Kill,
    Wipe,
}

fn default_watch_poll_interval_ms() -> u64 {
    5000
}

fn default_true() -> bool {
    true
}

fn default_stability_delay() -> u64 {
    500
}
fn default_upload_retries() -> u32 {
    3
}
fn default_use_backup_dps() -> bool {
    true
}

impl Default for AppConfig {
    fn default() -> Self {
        // Fallback default path for Windows
        let default_path = if cfg!(target_os = "windows") {
            if let Some(proj_dirs) = directories::UserDirs::new() {
                proj_dirs
                    .document_dir()
                    .map(|d| {
                        d.join("Guild Wars 2")
                            .join("addons")
                            .join("arcdps")
                            .join("arcdps.cbtlogs")
                    })
                    .unwrap_or_else(|| PathBuf::from("C:\\"))
            } else {
                PathBuf::from("C:\\")
            }
        } else {
            // Linux path fallback (Proton)
            if let Some(home_dir) = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf())
            {
                home_dir.join(".steam/steam/steamapps/compatdata/228200/pfx/drive_c/users/steamuser/Documents/Guild Wars 2/addons/arcdps/arcdps.cbtlogs")
            } else {
                PathBuf::from("/")
            }
        };

        Self {
            logs_directory: default_path.to_string_lossy().to_string(),
            dps_report_token: String::new(),
            discord_webhook: String::new(),
            discord_webhooks: Vec::new(),
            auto_upload: true,
                        autostart: false,
                        sound_notifications: true,
                        upload_sound_id: default_upload_sound_id(),
                        upload_sound_volume: default_upload_sound_volume(),
                        upload_custom_sound_path: None,
                        desktop_notifications: true,
            sessions: Vec::new(),
            wingman_enabled: false,
            wingman_account: String::new(),
            wingman_accounts: Vec::new(),
            vloxx_lcm_repair_done: false,
            mode_backfill_defaults_done: false,
            mode_backfill_ei_done: false,
            wvw_enabled: false,
            max_concurrent_uploads: 2,
            upload_paused: false,
            watch_stability_delay_ms: default_stability_delay(),
            watch_poll_interval_ms: default_watch_poll_interval_ms(),
            max_upload_retries: default_upload_retries(),
            min_log_seconds: 0.0,
            log_cache_max_files: default_log_cache_max_files(),
            stats_cache_max_logs: default_stats_cache_max_logs(),
            html_cache_max_files: default_html_cache_max_files(),
            reduce_motion: false,
            hide_on_startup: false,
            accent: String::new(),
            use_backup_dps: true,
            compact_mode: false,
            app_font: default_app_font(),
            app_sidebar_open: default_sidebar_open(),
            gw2_accounts: Vec::new(),
            squad_plans: Vec::new(),
        }
    }
}

/// Returns the full path to config.json in the OS app config directory.
pub fn get_config_path(app: &AppHandle) -> PathBuf {
    let mut config_dir = app
        .path()
        .app_config_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    // Ensure directory exists
    let _ = fs::create_dir_all(&config_dir);
    config_dir.push("config.json");
    config_dir
}

/// Directory holding config.json, history.json, deleted_paths.json, etc.
pub fn get_config_dir(app: &AppHandle) -> PathBuf {
    let dir = app
        .path()
        .app_config_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Config keys that are plain settings. Folder mirrors (`sessions`,
/// `squad_plans`) are intentionally excluded: SQL/DB is authoritative for them,
/// and older config.json copies may be stale.
const SETTING_CONFIG_KEYS: &[&str] = &[
    "logs_directory",
    "dps_report_token",
    "discord_webhook",
    "discord_webhooks",
    "auto_upload",
    "autostart",
    "sound_notifications",
        "upload_sound_id",
        "upload_sound_volume",
        "upload_custom_sound_path",
        "desktop_notifications",
    "wingman_enabled",
    "wingman_account",
    "wingman_accounts",
    "vloxx_lcm_repair_done",
    "mode_backfill_defaults_done",
    "mode_backfill_ei_done",
    "wvw_enabled",
    "max_concurrent_uploads",
    "upload_paused",
    "watch_stability_delay_ms",
    "watch_poll_interval_ms",
    "max_upload_retries",
    "min_log_seconds",
    "log_cache_max_files",
    "stats_cache_max_logs",
    "html_cache_max_files",
    "reduce_motion",
    "hide_on_startup",
    "accent",
    "use_backup_dps",
    "compact_mode",
    "app_font",
    "app_sidebar_open",
    "gw2_accounts",
];

fn parse_config_object(text: &str) -> Option<serde_json::Value> {
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    if value.is_object() {
        Some(value)
    } else {
        None
    }
}

fn read_config_object(path: &Path) -> Option<serde_json::Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| parse_config_object(&text))
}

/// Config.json backups in newest-first order. Includes the timestamped .bak /
/// .pre files and the .tmp files left by atomic writes, so recovery can use
/// either. The active config is excluded.
fn list_config_backups(app: &AppHandle, active: &Path) -> Vec<PathBuf> {
    let dir = get_config_dir(app);
    let mut paths = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path == active {
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if (name.starts_with("config.json") || name.starts_with("config.tmp."))
                && !name.contains(".corrupt.")
                && path.is_file()
            {
                paths.push(path);
            }
        }
    }
    paths.sort_by(|a, b| {
        let a_time = fs::metadata(a).and_then(|m| m.modified()).ok();
        let b_time = fs::metadata(b).and_then(|m| m.modified()).ok();
        match (a_time, b_time) {
            (Some(a), Some(b)) => a.cmp(&b),
            _ => std::cmp::Ordering::Equal,
        }
    });
    paths.reverse();
    paths
}

fn config_has_useful_settings(value: &serde_json::Value) -> bool {
    let has_logs = value
        .get("logs_directory")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if !has_logs {
        return false;
    }
    let has_token = value
        .get("dps_report_token")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let has_sessions = value
        .get("sessions")
        .and_then(|v| v.as_array())
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    let has_squads = value
        .get("squad_plans")
        .and_then(|v| v.as_array())
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    has_token || has_sessions || has_squads
}

/// Pick the newest backup that has a real log directory plus at least one
/// other meaningful setting. Falls back to the newest backup with a log
/// directory if no backup has a token/folder list.
fn choose_recovery_backup(
    candidates: &[PathBuf],
) -> Option<(PathBuf, serde_json::Map<String, serde_json::Value>)> {
    let mut fallback: Option<(PathBuf, serde_json::Map<String, serde_json::Value>)> = None;
    for path in candidates {
        let Some(value) = read_config_object(path) else {
            continue;
        };
        if config_has_useful_settings(&value) {
            return Some((path.clone(), value.as_object().cloned().unwrap_or_default()));
        }
        if fallback.is_none() && value.get("logs_directory").is_some() {
            fallback = Some((path.clone(), value.as_object().cloned().unwrap_or_default()));
        }
    }
    fallback
}

fn missing_setting_keys(map: &serde_json::Map<String, serde_json::Value>) -> Vec<&'static str> {
    SETTING_CONFIG_KEYS
        .iter()
        .copied()
        .filter(|key| !map.contains_key(*key))
        .collect()
}

/// Add only top-level settings that are absent from the active config.
/// Existing values always win; folder mirrors are never filled from old copies.
fn fill_missing_settings(
    base: &mut serde_json::Map<String, serde_json::Value>,
    backups: &[serde_json::Value],
) {
    for key in SETTING_CONFIG_KEYS {
        if base.contains_key(*key) {
            continue;
        }
        for value in backups {
            if let Some(found) = value.get(*key) {
                base.insert((*key).to_string(), found.clone());
                break;
            }
        }
    }
}

/// Load AppConfig from disk, repair an unreadable/partial config from the
/// newest useful backup, and fill any settings missing from the active file.
/// Existing values always win. Never writes defaults over an unreadable file.
/// Returns defaults only when there is no readable config and no usable backup.
fn recover_config_value(
    app: &AppHandle,
    path: &Path,
    active_text: Option<&str>,
) -> serde_json::Map<String, serde_json::Value> {
    if let Some(text) = active_text {
        if let Some(value) = parse_config_object(text) {
            return value.as_object().cloned().unwrap_or_default();
        }
    }

    let candidates = list_config_backups(app, path);
    let Some((backup_path, backup_value)) = choose_recovery_backup(&candidates) else {
        if active_text.is_some() {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let corrupt = path.with_extension(format!("corrupt.{stamp}"));
            if let Err(e) = fs::copy(path, &corrupt) {
                eprintln!("[config] Could not back up unreadable config.json: {e}");
            }
        }
        eprintln!("[config] No readable config.json or backup; using defaults");
        return serde_json::Map::new();
    };

    if active_text.is_some() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let corrupt = path.with_extension(format!("corrupt.{stamp}"));
        if let Err(e) = fs::copy(path, &corrupt) {
            eprintln!("[config] Could not back up unreadable config.json: {e}");
        }
    }

    let mut merged = backup_value;
    let backup_values: Vec<serde_json::Value> = candidates
        .iter()
        .filter_map(|candidate| read_config_object(candidate))
        .collect();
    fill_missing_settings(&mut merged, &backup_values);
    let mut merged_value = serde_json::Value::Object(merged);
    strip_legacy_config_mirrors(&mut merged_value);
    let json = serde_json::to_string_pretty(&merged_value)
        .unwrap_or_else(|_| "{}".to_string());
    if let Err(e) = write_atomic(path, json.as_bytes()) {
        eprintln!(
            "[config] Recovered in memory but could not write repaired config.json: {e}"
        );
    } else {
        eprintln!(
            "[config] Recovered unreadable config.json from {}",
            backup_path.display()
        );
    }
    merged_value.as_object().cloned().unwrap_or_default()
}

/// Load AppConfig from disk, repair an unreadable/partial config from the
/// newest useful backup, and fill any settings missing from the active file.
/// Existing values always win. Never writes defaults over an unreadable file.
/// Returns defaults only when there is no readable config and no usable backup.
pub fn load_config(app: &AppHandle) -> AppConfig {
    let path = get_config_path(app);
    let active_text = fs::read_to_string(&path).ok();
    let mut config_value = recover_config_value(app, &path, active_text.as_deref());

    // For a readable active config, fill only genuinely missing settings from
    // the newest backup that has each key. This repairs configs written by an
    // older build without overwriting anything the user changed. Skip backup
    // parsing entirely when the active file already has every setting.
    if !missing_setting_keys(&config_value).is_empty() {
        let backups: Vec<serde_json::Value> = list_config_backups(app, &path)
            .iter()
            .filter_map(|candidate| read_config_object(candidate))
            .collect();
        fill_missing_settings(&mut config_value, &backups);
    }

    let mut config: AppConfig =
        match serde_json::from_value(serde_json::Value::Object(config_value)) {
            Ok(config) => config,
            Err(e) => {
                eprintln!("[config] Failed to deserialize merged config.json: {e}; using defaults");
                AppConfig::default()
            }
        };

    // Once the shelf backfill has committed, SQL is authoritative for Folders.
    // Keep every other setting from config.json and replace only the folder mirror.
    if let Ok(Some(db_sessions)) = crate::db_normalization::load_sessions_db(app) {
        config.sessions = db_sessions;
    }

    // Migrate legacy single webhook → list (Phase 0, idempotent).
    if config.discord_webhooks.is_empty() && !config.discord_webhook.trim().is_empty() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        config.discord_webhooks.push(DiscordWebhook {
            id: format!("wh_{}", ts),
            label: String::new(),
            url: config.discord_webhook.trim().to_string(),
            enabled: true,
            filters: crate::config::WebhookFilters::default(),
            mention_roles: Vec::new(),
            mention: None,
            thread_id: None,
        });
        // Persist the migrated form so future loads don't re-seed.
        let _ = save_config(app, &config);
    }
    // Migrate legacy single `mention` → structured `mention_roles` (Tier D).
    // Idempotent: only fires when a webhook has the old string but no roles yet.
    let mut migrated = false;
    for wh in config.discord_webhooks.iter_mut() {
        if wh.mention_roles.is_empty() {
            if let Some(m) = wh.mention.as_ref() {
                let m = m.trim().to_string();
                if !m.is_empty() {
                    wh.mention_roles.push(WebhookRole {
                        label: "Mention".to_string(),
                        token: m,
                    });
                    migrated = true;
                }
            }
        }
        // Always clear the legacy field once roles drive the payload.
        if wh.mention.is_some() {
            wh.mention = None;
            migrated = true;
        }
    }
    if migrated {
        let _ = save_config(app, &config);
    }
    config
}

fn persist_config_at(
    path: &Path,
    db_conn: Option<&mut rusqlite::Connection>,
    config: &AppConfig,
    include_folders: bool,
    migrated: bool,
) -> Result<(), String> {
    if include_folders && migrated {
        let conn = db_conn.ok_or_else(|| "missing folder database connection".to_string())?;
        // SQL is authoritative and is written first. If the SQL write fails,
        // do not write the JSON mirror.
        crate::db_normalization::save_sessions_conn(conn, &config.sessions)?;
    }
    // Merge with the existing on-disk config instead of blind-overwriting it.
    // The frontend builds `AppConfig` from individual `$state` vars and may omit
    // fields (e.g. `hide_on_startup`) or fire a persist before `loadConfig` has
    // populated the vars (first-paint race) — a raw overwrite would reset those
    // omitted fields to Rust `Default` and silently wipe user settings. A
    // JSON-level deep merge keeps every key the caller didn't send, so a partial
    // write can never destroy stored config. Incoming values always win.
    let incoming = serde_json::to_value(config).map_err(|e| e.to_string())?;
    let mut merged = if path.exists() {
        if let Ok(existing_text) = fs::read_to_string(path) {
            if let Ok(mut existing) = serde_json::from_str::<serde_json::Value>(&existing_text) {
                if existing.is_object() {
                    existing
                        .as_object_mut()
                        .unwrap()
                        .extend(incoming.as_object().cloned().unwrap_or_default());
                    existing
                } else {
                    incoming
                }
            } else {
                incoming
            }
        } else {
            incoming
        }
    } else {
        incoming
    };
    if !include_folders && migrated {
        // Settings saves are not folder writes. Remove the embedded mirrors so
        // a settings autosave cannot resurrect stale folder/squad data.
        strip_legacy_config_mirrors(&mut merged);
    }
    let json = serde_json::to_string_pretty(&merged).map_err(|e| e.to_string())?;
    write_atomic(path, json.as_bytes())
}

/// Persist AppConfig to config.json atomically (write to .tmp, then rename).
///
/// `include_folders = true` keeps the old full-config behavior: write the SQL
/// folder mirror and the JSON `sessions` mirror. `false` is the settings-only
/// path: it writes settings but must not overwrite SQL folders or embed the
/// full folder/squad-plan arrays in config.json.
pub fn save_config_scoped(
    app: &AppHandle,
    config: &AppConfig,
    include_folders: bool,
) -> Result<(), String> {
    let migrated = crate::db_normalization::shelf_is_migrated(app)?;
    let path = get_config_path(app);
    if include_folders && migrated {
        let mut conn = crate::db::open_db(app)?;
        persist_config_at(&path, Some(&mut conn), config, true, migrated)
    } else {
        persist_config_at(&path, None, config, false, migrated)
    }
}

/// Remove the legacy embedded folder/squad mirrors from a config JSON value.
fn strip_legacy_config_mirrors(value: &mut serde_json::Value) {
    if let Some(obj) = value.as_object_mut() {
        obj.remove("sessions");
        obj.remove("squad_plans");
    }
}

/// Full-config compatibility writer used by legacy callers (rank sync, import,
/// migration). Writes SQL folders and the JSON mirrors.
pub fn save_config(app: &AppHandle, config: &AppConfig) -> Result<(), String> {
    save_config_scoped(app, config, true)
}

/// Returns the full path to history.json.
pub fn get_history_path(app: &AppHandle) -> PathBuf {
    let mut config_dir = app
        .path()
        .app_config_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    let _ = fs::create_dir_all(&config_dir);
    config_dir.push("history.json");
    config_dir
}

/// Read the legacy history.json array. Returns an empty vec when the file is
/// missing or malformed so callers can fall back to whatever is in SQLite.
fn read_history_json(app: &AppHandle) -> Vec<crate::uploader::UploadRecord> {
    let path = get_history_path(app);
    let Ok(content) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&content).unwrap_or_default()
}

/// Read every History row from an open connection, newest first. Returns None if
/// the query itself fails so callers can fall back to the JSON copy.
fn read_history_db(
    conn: &rusqlite::Connection,
) -> Option<Vec<crate::uploader::UploadRecord>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {HISTORY_COLUMNS} FROM history ORDER BY timestamp DESC, file_path DESC"
        ))
        .ok()?;
    let rows = stmt
        .query_map([], row_to_upload_record)
        .ok()?
        .filter_map(|row| row.ok())
        .collect();
    Some(rows)
}

/// Load the full upload history from disk. Prefers SQLite after the one-time
/// JSON import commits; before that, uses the JSON when the database is empty
/// or missing. A non-empty database from an older version is authoritative and
/// is not merged with the JSON rollback copy. Returns an empty vec only when
/// both sources are unavailable.
pub fn load_history(app: &AppHandle) -> Vec<crate::uploader::UploadRecord> {
    if crate::db::db_exists(app) {
        if let Ok(conn) = crate::db::open_db(app) {
            let imported = crate::db::history_json_imported_conn(&conn).unwrap_or(false);
            let db_rows = read_history_db(&conn);

            if imported {
                if let Some(rows) = db_rows {
                    return rows;
                }
            } else {
                let json_rows = read_history_json(app);
                return match db_rows {
                    Some(rows) if rows.is_empty() => json_rows,
                    // A non-empty database is authoritative. The legacy JSON is
                    // a rollback copy and may contain rows that were deleted,
                    // so do not merge them back in.
                    Some(rows) => rows,
                    None => json_rows,
                };
            }
        }
    }
    read_history_json(app)
}

/// Persist the upload history slice to history.json atomically.
/// Writes to SQLite when the DB exists (post-migration), otherwise falls back
/// to the legacy JSON file.
pub fn save_history(
    app: &AppHandle,
    history: &[crate::uploader::UploadRecord],
) -> Result<(), String> {
    #[cfg(test)]
    FULL_HISTORY_WRITES.fetch_add(1, Ordering::Relaxed);
    if crate::db::db_exists(app) {
        let conn = crate::db::open_db(app)?;
        let mut conn = conn;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM history", []).map_err(|e| e.to_string())?;
        for rec in history {
            crate::db::insert_record_pub(&tx, rec).map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        // Keep the watcher dedup set in sync with every persisted history write,
        // including records added earlier in the same session.
        crate::config::invalidate_history_set(app);
        return Ok(());
    }
    let path = get_history_path(app);
    let json = serde_json::to_string(history).map_err(|e| e.to_string())?;
    write_atomic(&path, json.as_bytes())?;
    crate::config::invalidate_history_set(app);
    Ok(())
}

#[cfg(test)]
static FULL_HISTORY_WRITES: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
pub fn test_full_history_write_count() -> u64 {
    FULL_HISTORY_WRITES.load(Ordering::Relaxed)
}

#[cfg(test)]
pub fn test_reset_full_history_writes() {
    FULL_HISTORY_WRITES.store(0, Ordering::Relaxed);
}

/// Targeted append used by `add_to_history` when the History DB exists. Kept
/// separate so tests can prove a normal add never reaches the full rewrite.
fn add_history_record_conn(
    conn: &mut rusqlite::Connection,
    record: &crate::uploader::UploadRecord,
) -> Result<bool, rusqlite::Error> {
    history_repo::upsert_history_record(conn, record)?;
    Ok(true)
}

/// Normalize a log file path: forward slashes, trim, lowercase — for dedup comparisons.
pub fn normalize_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let replaced = trimmed.replace('/', "\\");
    replaced.to_lowercase()
}

fn paths_from_strings(paths: impl IntoIterator<Item = String>) -> HashSet<String> {
    paths.into_iter().map(|path| normalize_path(&path)).collect()
}

fn paths_from_records(
    records: impl IntoIterator<Item = crate::uploader::UploadRecord>,
) -> HashSet<String> {
    paths_from_strings(records.into_iter().map(|record| record.file_path))
}

fn paths_from_json(content: &str) -> Option<HashSet<String>> {
    let history = serde_json::from_str::<Vec<crate::uploader::UploadRecord>>(content).ok()?;
    Some(paths_from_records(history))
}

fn paths_from_db(conn: &rusqlite::Connection) -> Option<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT file_path FROM history").ok()?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0)).ok()?;
    let db_paths: Result<Vec<String>, _> = rows.collect();
    let db_paths = db_paths.ok()?;
    if db_paths.is_empty() {
        return None;
    }
    let paths = paths_from_strings(db_paths);
    Some(paths)
}

/// In-memory set of normalized file paths present in the history store.
///
/// Loaded once at startup from `load_history_into_set`. Used by
/// `already_in_history()` to do an O(1) dedup check instead of loading
/// the full history from disk on every watcher detection.
pub static HISTORY_FILE_SET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

/// Load just the normalized file paths from the current history store.
///
/// Reads the `file_path` column from SQLite when possible, otherwise reads
/// history.json. Callers that only need the dedup set should use this instead
/// of `load_history`, which parses every record's full payload.
pub fn load_history_file_paths(app: &AppHandle) -> HashSet<String> {
    let paths = HashSet::new();

    if crate::db::db_exists(app) {
        if let Ok(conn) = crate::db::open_db(app) {
            if let Some(paths) = paths_from_db(&conn) {
                return paths;
            }
        }
    }

    let path = get_history_path(app);
    if path.exists() {
        if let Ok(content) = std::fs::read_to_string(path) {
            if let Some(paths) = paths_from_json(&content) {
                return paths;
            }
        }
    }

    paths
}

/// Load history into the in-memory file-path set. Called once at startup.
pub fn load_history_into_set(app: &AppHandle) {
    let set = HISTORY_FILE_SET.get_or_init(|| Mutex::new(HashSet::new()));
    let mut g = set.lock().unwrap();
    *g = load_history_file_paths(app);
}

/// Get a shared reference to the in-memory file-path set.
pub fn history_file_set() -> Option<std::sync::MutexGuard<'static, HashSet<String>>> {
    HISTORY_FILE_SET.get().and_then(|s| s.lock().ok())
}

/// Rebuild the in-memory file-path set from the current history store on disk.
pub fn invalidate_history_set(app: &AppHandle) {
    let Some(mut g) = history_file_set() else {
        return;
    };
    *g = load_history_file_paths(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targeted_add_does_not_increment_full_history_write_counter() {
        use rusqlite::Connection;

        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let record = crate::uploader::UploadRecord {
            file_path: "C:/Logs/A.zevtc".to_string(),
            file_name: "A.zevtc".to_string(),
            status: "Completed".to_string(),
            ..Default::default()
        };

        test_reset_full_history_writes();
        let before = test_full_history_write_count();
        add_history_record_conn(&mut conn, &record).unwrap();
        assert_eq!(test_full_history_write_count(), before);
    }

    #[test]
    fn path_set_normalizes_and_dedups() {
        let set = paths_from_records(vec![
            crate::uploader::UploadRecord {
                file_path: "C:/Logs/Fight.zevtc".to_string(),
                ..Default::default()
            },
            crate::uploader::UploadRecord {
                file_path: "c:\\logs\\fight.zevtc".to_string(),
                ..Default::default()
            },
        ]);
        assert_eq!(
            set,
            std::collections::HashSet::from([normalize_path("C:/Logs/Fight.zevtc")])
        );
    }

    #[test]
    fn paths_from_json_parses_and_rejects_invalid_json() {
        let set = paths_from_json(
            r#"[{"file_name":"A.zevtc","file_path":"C:/Logs/A.zevtc","timestamp":"","status":"Uploaded","notes":[]}]"#,
        )
        .unwrap();
        assert_eq!(
            set,
            std::collections::HashSet::from([normalize_path("C:/Logs/A.zevtc")])
        );

        assert!(paths_from_json("not json").is_none());
    }

    #[test]
    fn paths_from_db_reads_only_the_path_column() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE history (file_path TEXT, boss_name TEXT);
             INSERT INTO history VALUES ('C:/Logs/A.zevtc', 'Cerus');
             INSERT INTO history VALUES ('c:/logs/a.zevtc', NULL);",
        )
        .unwrap();

        let set = paths_from_db(&conn).unwrap();
        assert_eq!(
            set,
            std::collections::HashSet::from([normalize_path("C:/Logs/A.zevtc")])
        );
    }

    #[test]
    fn paths_from_db_returns_none_for_an_empty_table() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE history (file_path TEXT);")
            .unwrap();

        assert!(paths_from_db(&conn).is_none());
    }

    #[test]
    fn settings_save_strips_legacy_mirrors_but_keeps_other_settings() {
        let mut value = serde_json::json!({
            "sessions": [{"id": "root", "logs": []}],
            "squad_plans": [{"id": "plan"}],
            "auto_upload": false,
            "accent": "#123456"
        });

        strip_legacy_config_mirrors(&mut value);

        assert!(value.get("sessions").is_none());
        assert!(value.get("squad_plans").is_none());
        assert_eq!(value["auto_upload"], false);
        assert_eq!(value["accent"], "#123456");
    }

    #[test]
    fn partial_config_without_folder_mirrors_deserializes() {
        let config: AppConfig = serde_json::from_str(
            r#"{
                "logs_directory": "D:\\ArcLogs\\arcdps.cbtlogs",
                "dps_report_token": "token",
                "auto_upload": true
            }"#,
        )
        .unwrap();

        assert_eq!(config.logs_directory, "D:\\ArcLogs\\arcdps.cbtlogs");
        assert_eq!(config.dps_report_token, "token");
        assert!(config.sessions.is_empty());
        assert!(config.squad_plans.is_empty());
        assert!(config.discord_webhooks.is_empty());
    }

    #[test]
    fn fill_missing_settings_keeps_active_values_and_skips_folder_mirrors() {
        let mut base = serde_json::Map::new();
        base.insert(
            "logs_directory".to_string(),
            serde_json::json!("D:\\ArcLogs\\arcdps.cbtlogs"),
        );
        base.insert("app_font".to_string(), serde_json::json!("dm-sans"));

        let older = serde_json::json!({
            "logs_directory": "C:\\OldLogs",
            "app_font": "outfit",
            "accent": "#ffffff",
            "sessions": [{"id": "old-folder"}]
        });

        fill_missing_settings(&mut base, &[older]);

        assert_eq!(
            base["logs_directory"],
            "D:\\ArcLogs\\arcdps.cbtlogs"
        );
        assert_eq!(base["app_font"], "dm-sans");
        assert_eq!(base["accent"], "#ffffff");
        assert!(base.get("sessions").is_none());
    }

    fn test_session(name: &str) -> crate::config::SavedSession {
        crate::config::SavedSession {
            id: name.to_string(),
            name: name.to_string(),
            color: "#ffffff".to_string(),
            logs: vec![crate::uploader::UploadRecord {
                file_name: format!("{name}.zevtc"),
                file_path: format!("D:\\Logs\\{name}.zevtc"),
                status: "Completed".to_string(),
                ..Default::default()
            }],
            subfolders: None,
        }
    }

    fn scope_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gw2-dbnorm-scope-{}-{}",
            tag,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn settings_save_leaves_sql_folders_and_json_mirror_untouched() {
        let dir = scope_dir("settings");
        let config_path = dir.join("config.json");
        let db_path = dir.join("history.db");
        let mut conn = rusqlite::Connection::open(&db_path).unwrap();
        crate::db_normalization::ensure_shelf_tables(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS history_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO history_meta (key, value) VALUES (?1, ?2)",
            rusqlite::params!["db_normalization_v1", "1"],
        )
        .unwrap();

        let authoritative = test_session("Authoritative");
        crate::db_normalization::save_sessions_conn(&mut conn, &[authoritative]).unwrap();
        let before = serde_json::to_value(
            crate::db_normalization::load_sessions_conn(&conn).unwrap(),
        )
        .unwrap();

        // A stale in-memory folder list must not reach SQL or the JSON mirror.
        let stale = test_session("Stale");
        let mut settings = crate::config::AppConfig::default();
        settings.sessions = vec![stale];
        persist_config_at(&config_path, Some(&mut conn), &settings, false, true).unwrap();

        let after = serde_json::to_value(
            crate::db_normalization::load_sessions_conn(&conn).unwrap(),
        )
        .unwrap();
        assert_eq!(before, after);

        let json = fs::read_to_string(&config_path).unwrap();
        assert!(!json.contains("\"sessions\""));
        assert!(!json.contains("\"squad_plans\""));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn folder_save_writes_sql_and_the_json_mirror() {
        let dir = scope_dir("folder");
        let config_path = dir.join("config.json");
        let db_path = dir.join("history.db");
        let mut conn = rusqlite::Connection::open(&db_path).unwrap();
        crate::db_normalization::ensure_shelf_tables(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS history_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO history_meta (key, value) VALUES (?1, ?2)",
            rusqlite::params!["db_normalization_v1", "1"],
        )
        .unwrap();

        let folder = test_session("FolderSave");
        let mut settings = crate::config::AppConfig::default();
        settings.sessions = vec![folder];
        persist_config_at(&config_path, Some(&mut conn), &settings, true, true).unwrap();

        let loaded = crate::db_normalization::load_sessions_conn(&conn).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "FolderSave");

        let json = fs::read_to_string(&config_path).unwrap();
        assert!(json.contains("\"sessions\""));
        assert!(json.contains("FolderSave"));

        let _ = fs::remove_dir_all(dir);
    }
}

/// Persisted set of log file paths the user deleted from the Uploads Feed.
/// arcdps keeps re-writing/re-touching the source .zevtc, so a purely in-memory
/// removal would re-trigger the watcher and re-add the same path. We remember
/// deleted paths here and skip re-detected ones at queue time.
pub fn load_deleted_paths(app: &AppHandle) -> std::collections::HashSet<String> {
    match crate::db_normalization::load_deleted_paths_db(app) {
        Ok(Some(paths)) => return paths,
        Ok(None) => {}
        Err(e) => eprintln!("Failed to read deleted paths from SQLite, using JSON: {e}"),
    }
    let path = get_deleted_paths_path(app);
    if path.exists() {
        if let Ok(content) = fs::read_to_string(path) {
            if let Ok(arr) = serde_json::from_str::<Vec<String>>(&content) {
                return arr.into_iter().map(|s| normalize_path(&s)).collect();
            }
        }
    }
    std::collections::HashSet::new()
}

/// Persist the set of user-deleted log paths (so the watcher won't re-add them).
pub fn save_deleted_paths(
    app: &AppHandle,
    paths: &std::collections::HashSet<String>,
) -> Result<(), String> {
    match crate::db_normalization::save_deleted_paths_db(app, paths) {
        Ok(Some(())) => return Ok(()),
        Ok(None) => {}
        Err(e) => return Err(e),
    }
    let path = get_deleted_paths_path(app);
    let normalized_paths: std::collections::HashSet<String> =
        paths.iter().map(|s| normalize_path(s)).collect();
    let json = serde_json::to_string(&normalized_paths.iter().collect::<Vec<_>>())
        .map_err(|e| e.to_string())?;
    write_atomic(&path, json.as_bytes())
}

/// Returns the path to deleted_paths.json.
pub fn get_deleted_paths_path(app: &AppHandle) -> PathBuf {
    let mut config_dir = app
        .path()
        .app_config_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    let _ = fs::create_dir_all(&config_dir);
    config_dir.push("deleted_paths.json");
    config_dir
}

/// Merge precomputed record updates into history under the history lock.
///
/// Used by the startup self-heals / status poll in uploader.rs: they do their
/// (possibly network-bound) computation on a *snapshot* copy, then apply just the
/// changed records here so a concurrent upload's lock-guarded write is preserved
/// instead of clobbered. `updates` is keyed by `file_path`; matching history rows
/// are replaced in place. Returns true if anything changed.
pub fn merge_history_updates(
    app: &AppHandle,
    updates: &std::collections::HashMap<String, crate::uploader::UploadRecord>,
) -> Result<(), String> {
    if updates.is_empty() {
        return Ok(());
    }
    if let Some(replaced) = with_history_db(app, |conn| {
            let replaced = history_repo::replace_history_rows_tx(conn, updates)?;
            Ok(replaced > 0)
        })? {
            if replaced {
                crate::config::invalidate_history_set(app);
            }
            return Ok(());
        }
        with_history_mut(app, |history| {
            let mut changed = false;
            for rec in history.iter_mut() {
                if let Some(u) = updates.get(&rec.file_path) {
                    *rec = u.clone();
                    changed = true;
                }
            }
            changed
        })
    }

/// Append a single UploadRecord to history.json. Adds to the front; dedupes by file_path.
pub fn add_to_history(
    app: &AppHandle,
    record: crate::uploader::UploadRecord,
) -> Result<(), String> {
    if let Some(_) = with_history_db(app, |conn| {
            add_history_record_conn(conn, &record)
        })? {
            crate::config::invalidate_history_set(app);
            return Ok(());
        }
        with_history_mut(app, |history| {
            // Remove if duplicate path already exists to avoid duplicate entries
            history.retain(|r| r.file_path != record.file_path);
            history.insert(0, record.clone()); // prepend so newest logs appear first
            true
        })
    }

/// Persisted ordering of the Uploads Feed: only the ordered `file_path`s,
/// resolved against history.json on launch. Keeps the Feed faithful across
/// restarts without duplicating the record data.
pub fn get_feed_path(app: &AppHandle) -> PathBuf {
    let mut config_dir = app
        .path()
        .app_config_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    let _ = fs::create_dir_all(&config_dir);
    config_dir.push("feed.json");
    config_dir
}

/// Load the current upload-feed file paths (for the Feed tab) from disk.
pub fn load_feed(app: &AppHandle) -> Vec<String> {
    match crate::db_normalization::load_feed_db(app) {
        Ok(Some(paths)) => {
            let mut seen = std::collections::HashSet::new();
            return paths
                .into_iter()
                .filter(|p| seen.insert(p.clone()))
                .collect();
        }
        Ok(None) => {}
        Err(e) => eprintln!("Failed to read feed order from SQLite, using JSON: {e}"),
    }
    let path = get_feed_path(app);
    if path.exists() {
        if let Ok(content) = fs::read_to_string(path) {
            if let Ok(paths) = serde_json::from_str::<Vec<String>>(&content) {
                // Drop any duplicate entries so the Feed never shows a path twice.
                let mut seen = std::collections::HashSet::new();
                return paths
                    .into_iter()
                    .filter(|p| seen.insert(p.clone()))
                    .collect();
            }
        }
    }
    Vec::new()
}

/// Persist the feed file paths to feed.json.
pub fn save_feed(app: &AppHandle, paths: &[String]) -> Result<(), String> {
    match crate::db_normalization::save_feed_db(app, paths) {
        Ok(Some(())) => return Ok(()),
        Ok(None) => {}
        Err(e) => return Err(e),
    }
    let path = get_feed_path(app);
    let json = serde_json::to_string(paths).map_err(|e| e.to_string())?;
    write_atomic(&path, json.as_bytes())
}

/// Load Feed rows with snapshots. Falls back to path-only JSON only when the
/// shelf migration has not run yet; after that, missing snapshots are explicit
/// entries rather than a reason to read stale JSON.
pub fn load_feed_entries(app: &AppHandle) -> Vec<crate::db_normalization::FeedEntry> {
    match crate::db_normalization::load_feed_entries_db(app) {
        Ok(Some(entries)) => return entries,
        Ok(None) => {}
        Err(e) => eprintln!("Failed to read feed snapshots from SQLite, using JSON: {e}"),
    }
    // Pre-migration (or SQL read failure): resolve the persisted path list
    // against History so the Feed still renders real records instead of showing
    // every entry as missing.
    let history = load_history(app);
    load_feed(app)
        .into_iter()
        .map(|file_path| {
            let normalized = crate::config::normalize_path(&file_path);
            let record = history
                .iter()
                .find(|r| crate::config::normalize_path(&r.file_path) == normalized)
                .cloned();
            crate::db_normalization::FeedEntry {
                file_path: normalized,
                record,
            }
        })
        .collect()
}

/// Persist Feed snapshots and keep the legacy feed.json path list for rollback.
pub fn save_feed_entries(
    app: &AppHandle,
    entries: &[crate::db_normalization::FeedEntryPayload],
) -> Result<(), String> {
    match crate::db_normalization::save_feed_entries_db(app, entries) {
        Ok(Some(())) => {}
        Ok(None) => {
            return save_feed(
                app,
                &entries
                    .iter()
                    .map(|e| e.file_path.clone())
                    .collect::<Vec<_>>(),
            )
        }
        Err(e) => return Err(e),
    }
    let paths: Vec<String> = entries.iter().map(|e| e.file_path.clone()).collect();
    let path = get_feed_path(app);
    let json = serde_json::to_string(&paths).map_err(|e| e.to_string())?;
    write_atomic(&path, json.as_bytes())
}
