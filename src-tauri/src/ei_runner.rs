// Portal Protocol - Log Uploader & Log Manager Suite
// Copyright (C) 2026 Mestiak
// Licensed under MIT License

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::uploader::is_legendary_cm;
use serde_json::Value;
use tauri::{AppHandle, Manager};

/// Wait for an EI child process without detaching a watcher thread. On timeout
/// the child is killed and reaped here, so a hung parse cannot leave a .NET
/// process or a blocked thread behind.
fn wait_child_with_timeout(mut child: Child, timeout: Duration) -> Result<std::process::ExitStatus, String> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("failed to wait for Elite Insights: {}", e));
            }
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Elite Insights timed out after 120s (killed).".to_string());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Keep the on-disk EI cache bounded so `ei_cache/` can't accumulate forever.
fn ei_cache_dir(app: &AppHandle) -> PathBuf {
    let mut dir = app
        .path()
        .app_cache_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    dir.push("ei_cache");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn ei_cache_path(app: &AppHandle, permalink: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    permalink.hash(&mut hasher);
    let hash = hasher.finish();
    let clean = permalink.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    ei_cache_dir(app).join(format!("{}_ei_{:x}.json.gz", clean, hash))
}

/// Stable cache key for a local EVTC path. Same hash/clean strategy as the
/// permalink cache, so local EI results can be looked up from the same `ei_cache/`
/// directory without collisions.
fn ei_cache_path_local(app: &AppHandle, local_path: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    local_path.hash(&mut hasher);
    let hash = hasher.finish();
    let clean = local_path.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    ei_cache_dir(app).join(format!("{}_ei_{:x}.json.gz", clean, hash))
}

/// Directory for cached EI HTML report files. Separate from `ei_cache/`
/// (which stores gzipped JSON) so each can be cleared independently in Settings.
fn ei_html_cache_dir(app: &AppHandle) -> PathBuf {
    let mut dir = app
        .path()
        .app_cache_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    dir.push("ei_cache_html");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Cache key for a local EVTC path. Same hash strategy as the JSON cache
/// so HTML reports are looked up from `ei_cache_html/` without collisions.
fn ei_html_cache_path(app: &AppHandle, local_path: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    local_path.hash(&mut hasher);
    let hash = hasher.finish();
    let clean = local_path.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    ei_html_cache_dir(app).join(format!("{}_ei_html_{:x}.html", clean, hash))
}

/// Read a cached EI result from DISK only (gzipped JSON). The in-RAM copy is
/// intentionally NOT retained — holding a full EI Value (2-34 MB) in memory per
/// log was the bulk of the 1.6 GB bloat. Callers get a fresh parse on each open;
/// the local disk read is fast. Fix 3.
fn ei_cache_get(app: &AppHandle, permalink: &str) -> Option<Value> {
    let path = ei_cache_path(app, permalink);
    if path.exists() {
        if let Ok(gz) = std::fs::read(&path) {
            use std::io::Read;
            let mut decoder = flate2::read::GzDecoder::new(&gz[..]);
            let mut s = String::new();
            if decoder.read_to_string(&mut s).is_ok() {
                if let Ok(v) = serde_json::from_str::<Value>(&s) {
                    return Some(v);
                }
            }
        }
    }
    None
}

/// Write an EI result to disk (gzipped) and prune the on-disk cache. No in-RAM
/// copy is kept (see ei_cache_get). Fix 3: kills the RAM bloat.
fn ei_cache_put(app: &AppHandle, permalink: String, raw: Value) {
    let path = ei_cache_path(app, &permalink);
    if let Ok(json_str) = serde_json::to_string(&raw) {
        // gzip to keep the cache light (EI JSON is 2-34 MB; gzip -> ~10% of that).
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        if encoder.write_all(json_str.as_bytes()).is_ok() {
            if let Ok(gz) = encoder.finish() {
                let _ = std::fs::write(path, gz);
            }
        }
    }
    // Fix 3b: bound the on-disk cache so it can't grow without limit.
    ei_cache_prune_disk(app);
}

/// Keep the on-disk EI cache bounded: delete the oldest `.gz` files beyond
/// the configured cap (`log_cache_max_files`) so `ei_cache/` can't accumulate
/// forever. A value of 0 means unbounded (legacy behaviour).
pub fn ei_cache_prune_disk(app: &AppHandle) {
    let cap = crate::config::load_config(app).log_cache_max_files;
    // 0 => unbounded; nothing to prune.
    if cap == 0 {
        return;
    }
    let dir = ei_cache_dir(app);
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            // Stats caches are bounded separately by `stats_cache_max_logs`
            // (count of logs), so the raw/EI file cap must not evict them.
            if p.extension().and_then(|x| x.to_str()) == Some("gz")
                && !is_stats_cache_name(name)
            {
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

/// Total size (bytes) and file count of raw EI JSON in `ei_cache/`. Stats
/// payloads are excluded because they have their own cap and readout.
fn ei_cache_size(app: &AppHandle) -> (u64, usize) {
    let dir = ei_cache_dir(app);
    let mut total_bytes: u64 = 0;
    let mut file_count: usize = 0;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().into_string().unwrap_or_default();
            // Stats payloads are bounded by their own cap; report only raw EI JSON here.
            if is_stats_cache_name(&name) {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    total_bytes += meta.len();
                    file_count += 1;
                }
            }
        }
    }
    (total_bytes, file_count)
}

fn is_stats_cache_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".json.gz") else { return false; };
    let Some((_, hash)) = stem.rsplit_once("_stats_") else { return false; };
    !hash.is_empty() && hash.chars().all(|c| c.is_ascii_hexdigit())
}

fn stats_cache_files(app: &AppHandle) -> Vec<(std::time::SystemTime, std::path::PathBuf)> {
    let dir = ei_cache_dir(app);
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !is_stats_cache_name(name) {
                continue;
            }
            if let Ok(meta) = std::fs::metadata(&p) {
                if let Ok(m) = meta.modified() {
                    files.push((m, p));
                }
            }
        }
    }
    files
}

/// Cap the number of compact Stats caches by log count. Oldest are evicted
/// beyond `stats_cache_max_logs`; 0 = unbounded. Counts logs, not raw EI files.
pub fn stats_cache_prune_disk(app: &AppHandle) {
    let cap = crate::config::load_config(app).stats_cache_max_logs;
    if cap == 0 {
        return;
    }
    let mut files = stats_cache_files(app);
    if files.len() <= cap {
        return;
    }
    files.sort_by(|a, b| b.0.cmp(&a.0)); // newest first
    for (_, p) in files.iter().skip(cap) {
        let _ = std::fs::remove_file(p);
    }
}

fn stats_cache_size(app: &AppHandle) -> (u64, usize) {
    let mut total_bytes: u64 = 0;
    let mut file_count: usize = 0;
    for (_, p) in stats_cache_files(app) {
        if let Ok(meta) = std::fs::metadata(&p) {
            total_bytes += meta.len();
            file_count += 1;
        }
    }
    (total_bytes, file_count)
}

#[tauri::command]
/// Returns (size_bytes, file_count) of the compact Stats caches only.
pub async fn get_stats_cache_size(app: AppHandle) -> Result<(u64, usize), String> {
    Ok(stats_cache_size(&app))
}

#[tauri::command]
/// Evict compact Stats caches beyond the configured log cap.
pub async fn prune_stats_cache(app: AppHandle) -> Result<(), String> {
    stats_cache_prune_disk(&app);
    Ok(())
}

#[tauri::command]
/// Delete every compact Stats cache file (the `_stats_` payloads only).
pub async fn clear_stats_cache(app: AppHandle) -> Result<(), String> {
    let dir = ei_cache_dir(&app);
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if is_stats_cache_name(name) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    Ok(())
}

#[tauri::command]
/// Returns (size_bytes, file_count) of raw EI JSON only; Stats payloads are excluded.
pub async fn get_ei_cache_size(app: AppHandle) -> Result<(u64, usize), String> {
    Ok(ei_cache_size(&app))
}

/// Delete every cached EI JSON file. Stats payloads and the HTML report cache
/// are separate and left alone.
#[tauri::command]
pub async fn clear_ei_cache(app: AppHandle) -> Result<(), String> {
    let dir = ei_cache_dir(&app);
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().into_string().unwrap_or_default();
            if is_stats_cache_name(&name) {
                continue;
            }
            let path = entry.path();
            if path.is_file() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    Ok(())
}

/// Keep the on-disk HTML cache bounded: delete the oldest `.html` files
/// beyond the configured cap (`html_cache_max_files`). 0 = unbounded.
pub fn ei_html_cache_prune_disk(app: &AppHandle) {
    let cap = crate::config::load_config(app).html_cache_max_files;
    if cap == 0 {
        return;
    }
    let dir = ei_html_cache_dir(app);
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("html") {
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

/// Candidate locations for a bundled resource (`rel` like
/// `resources/ei/GuildWars2EliteInsights-CLI.exe`). In a packaged build the
/// file lives under `resource_dir()`; under `tauri dev`, `resource_dir()` is
/// unreliable (it points at the project/target dir, not `src-tauri/resources`),
/// so we also try `CARGO_MANIFEST_DIR/resources` — the actual on-disk location
/// during development. Callers keep the first candidate that exists.
fn ei_resource_candidates(app: &AppHandle, rel: &str) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Ok(rd) = app.path().resource_dir() {
        v.push(rd.join(rel));
    }
    // Dev fallback: <src-tauri>/resources/... (set by cargo at compile time).
    v.push(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel));
    v
}

/// Path to the bundled EI CLI executable inside the installed app's resources.
fn ei_binary_path(app: &AppHandle) -> Option<PathBuf> {
    for c in ei_resource_candidates(app, "resources/ei/GuildWars2EliteInsights-CLI.exe") {
        if c.exists() {
            return Some(c);
        }
    }
    app.path()
        .resource_dir()
        .ok()
        .map(|p| p.join("resources/ei/GuildWars2EliteInsights-CLI.exe"))
}

/// Path to the bundled JSON-only EI config.
fn ei_config_path(app: &AppHandle) -> Option<PathBuf> {
    for c in ei_resource_candidates(app, "resources/ei/Settings/portal_protocol.conf") {
        if c.exists() {
            return Some(c);
        }
    }
    app.path()
        .resource_dir()
        .ok()
        .map(|p| p.join("resources/ei/Settings/portal_protocol.conf"))
}

/// Path to the HTML-generating EI config (separate from the JSON-only
/// `portal_protocol.conf` so upload-time parsing stays lean).
fn ei_html_config_path(app: &AppHandle) -> Option<PathBuf> {
    for c in ei_resource_candidates(app, "resources/ei/Settings/portal_protocol_html.conf") {
        if c.exists() {
            return Some(c);
        }
    }
    app.path()
        .resource_dir()
        .ok()
        .map(|p| p.join("resources/ei/Settings/portal_protocol_html.conf"))
}

/// Local EI parsing is ON by default (it is the primary data source). Set
/// `PORTAL_USE_EI=0` to opt out; any other value (including unset) means enabled.
pub fn ei_enabled() -> bool {
    match std::env::var("PORTAL_USE_EI") {
        Ok(v) => v != "0",
        Err(_) => true,
    }
}

/// Best-effort check that the .NET 10 Desktop Runtime EI needs is present.
/// Framework-dependent EI requires `dotnet` on PATH OR the runtime registered
/// under the user's dotnet root. We probe by resolving `dotnet` (cheap, and the
/// app already runs under a .NET-capable host on dev machines). Returns an error
/// string with the download URL when missing.
/// Sanity-check the bundled Elite Insights resources. Returns Ok(()) when the
/// required files are present; Err with a human-readable message otherwise.
/// This catches installer/bundle drift (missing DLLs) before an upload fails.
pub fn check_bundled_ei(app: &AppHandle) -> Result<(), String> {
    let required = [
        "resources/ei/GuildWars2EliteInsights-CLI.exe",
        "resources/ei/GuildWars2EliteInsights-CLI.dll",
        "resources/ei/GW2EIEvtcParser.dll",
        "resources/ei/GW2EIParserCommons.dll",
        "resources/ei/GW2EIWingman.dll",
        "resources/ei/Settings/portal_protocol.conf",
    ];
    let mut missing = Vec::new();
    for rel in required {
        let found = ei_resource_candidates(app, rel).into_iter().any(|p| p.exists());
        if !found {
            missing.push(rel);
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Bundled Elite Insights is incomplete — missing: {}. Reinstall Portal Protocol.",
            missing.join(", ")
        ))
    }
}

pub fn check_dotnet_runtime() -> Result<(), String> {
    let mut cmd = Command::new("dotnet");
    cmd.arg("--list-runtimes");
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    if cmd.status().is_ok() {
        // Ensure the Desktop runtime (not just core) is present for .NET 10.
        let mut probe_cmd = Command::new("dotnet");
        probe_cmd.arg("--list-runtimes");
        #[cfg(windows)]
        probe_cmd.creation_flags(0x08000000);
        let out = probe_cmd.output().ok();
        if let Some(o) = out {
            let s = String::from_utf8_lossy(&o.stdout);
            if s.contains("Microsoft.WindowsDesktop.App 10.") {
                return Ok(());
            }
        }
    }
    // Fallback: probe the shared framework directory for a .NET 10 install.
    if let Some(local) = dirs_local_data_dir() {
        let probe = local.join("Microsoft\\dotnet\\shared\\Microsoft.WindowsDesktop.App");
        if probe.exists() {
            if let Ok(entries) = std::fs::read_dir(&probe) {
                for e in entries.flatten() {
                    let name = e.file_name();
                    let s = name.to_string_lossy();
                    if s.starts_with("10.") {
                        return Ok(());
                    }
                }
            }
        }
    }
    Err(
        "Elite Insights needs the .NET 10 Desktop Runtime. Install it (free) from \
         https://dotnet.microsoft.com/download/dotnet/10.0 — then restart Portal Protocol."
            .to_string(),
    )
}

/// Run the bundled EI on a local .evtc/.zevtc and return its native `*.json`
/// as a `Value`. EI writes `<input>_<encounter>_<result>.json` next to the
/// input file; we find it, read it, then delete the temp copy + output so the
/// raw 2 MB EI JSON never lingers (the slim result is cached by the caller).
pub fn run_ei(app: &AppHandle, input: &Path) -> Result<Value, String> {
    let bin = ei_binary_path(app).ok_or_else(|| {
        "Elite Insights binary not found in app resources (resources/ei).".to_string()
    })?;
    let cfg = ei_config_path(app).ok_or_else(|| {
        "Elite Insights config not found in app resources (resources/ei/Settings).".to_string()
    })?;
    if !input.exists() {
        return Err(format!(
            "local log file does not exist: {}",
            input.display()
        ));
    }
    // EI needs a real Windows path (it resolves via the OS loader, not MSYS).
    let input_win = path_to_windows(input);
    let mut cmd = Command::new(&bin);
    cmd.arg("-c").arg(path_to_windows(&cfg)).arg(&input_win);
    // CREATE_NO_WINDOW (0x08000000): EI is a console binary; without this a
    // visible console window flashes on every upload. Mirror lib.rs:91.
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    // Spawn (don't .status()) so we can bound the parse. EI is normally quick,
    // but a hung/misbehaving dotnet process must not pin a blocking-pool thread
    // and leave a zombied process forever — poll `try_wait()` on a 25ms cadence
    // and kill/reap the child if it overruns. The caller wraps this in
    // spawn_blocking and treats any Err as best-effort (falls back to dps.report),
    // so returning Err here is safe and breaks nothing.
    const EI_TIMEOUT: Duration = Duration::from_secs(120);
    let child: Child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn Elite Insights: {}", e))?;

    let status = wait_child_with_timeout(child, EI_TIMEOUT)?;
    if !status.success() {
        return Err(format!("Elite Insights exited with status {}", status));
    }
    // EI names the output `<stem>_<encounter>_<result>.json`. Find it.
    let stem = input.file_stem().map(|s| s.to_string_lossy().to_string());
    let parent = input.parent().unwrap_or_else(|| Path::new("."));
    let mut found: Option<PathBuf> = None;
    if let Ok(entries) = std::fs::read_dir(parent) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("json")
                && stem
                    .as_ref()
                    .map(|s| {
                        p.file_name()
                            .map(|n| n.to_string_lossy().contains(s.as_str()))
                            .unwrap_or(false)
                    })
                    .unwrap_or(false)
            {
                found = Some(p);
                break;
            }
        }
    }
    let out = found.ok_or_else(|| {
        format!(
            "Elite Insights produced no JSON for {} (is the .NET 10 Desktop Runtime installed?)",
            input.display()
        )
    })?;
    let s =
        std::fs::read_to_string(&out).map_err(|e| format!("failed reading EI output: {}", e))?;
    let val: Value =
        serde_json::from_str(&s).map_err(|e| format!("invalid EI JSON output: {}", e))?;
    // Clean up the raw EI output + the temp input copy; caller caches the slim result.
    let _ = std::fs::remove_file(&out);
    // EI also writes a diagnostic .log next to the source log; sweep it too.
    if let Some(stem) = input.file_stem().map(|s| s.to_string_lossy().to_string()) {
        if let Some(parent) = input.parent() {
            if let Ok(entries) = std::fs::read_dir(parent) {
                for e in entries.flatten() {
                    let p = e.path();
                    if let Some(ext) = p.extension().and_then(|x| x.to_str()) {
                        if (ext == "log" || ext == "html")
                            && p.file_name().map(|n| n.to_string_lossy().starts_with(&stem)).unwrap_or(false)
                        {
                            let _ = std::fs::remove_file(&p);
                        }
                    }
                }
            }
        }
    }
    Ok(val)
}

/// Like `run_ei`, but uses the HTML-generating config to produce the
/// standalone `.html` report that EI emits. Returns the path to the
/// generated HTML file. The JSON output (also produced by the HTML config)
/// is deleted since the caller only needs the HTML.
fn run_ei_html(app: &AppHandle, input: &Path) -> Result<PathBuf, String> {
    let bin = ei_binary_path(app).ok_or_else(|| {
        "Elite Insights binary not found in app resources (resources/ei).".to_string()
    })?;
    let cfg = ei_html_config_path(app).ok_or_else(|| {
        "Elite Insights HTML config not found in app resources (resources/ei/Settings).".to_string()
    })?;
    if !input.exists() {
        return Err(format!(
            "local log file does not exist: {}",
            input.display()
        ));
    }
    let input_win = path_to_windows(input);
    let mut cmd = Command::new(&bin);
    cmd.arg("-c").arg(path_to_windows(&cfg)).arg(&input_win);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    const EI_TIMEOUT: Duration = Duration::from_secs(120);
    let child: Child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn Elite Insights: {}", e))?;
    let status = wait_child_with_timeout(child, EI_TIMEOUT)?;
    if !status.success() {
        return Err(format!("Elite Insights exited with status {}", status));
    }
    // EI names the output `<stem>_<encounter>_<result>.html`. Find it.
    let stem = input.file_stem().map(|s| s.to_string_lossy().to_string());
    let parent = input.parent().unwrap_or_else(|| Path::new("."));
    let mut found: Option<PathBuf> = None;
    if let Ok(entries) = std::fs::read_dir(parent) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("html")
                && stem
                    .as_ref()
                    .map(|s| {
                        p.file_name()
                            .map(|n| n.to_string_lossy().contains(s.as_str()))
                            .unwrap_or(false)
                    })
                    .unwrap_or(false)
            {
                found = Some(p);
                break;
            }
        }
    }
    let out = found.ok_or_else(|| {
        format!(
            "Elite Insights produced no HTML for {} (is the .NET 10 Desktop Runtime installed?)",
            input.display()
        )
    })?;
    // Clean up the JSON output (EI produces both with the HTML config).
    let _ = std::fs::remove_file(out.with_extension("json"));
    Ok(out)
}

/// Run EI with the HTML-generating config and return BOTH the generated JSON
/// and HTML file paths without deleting them, so they can be uploaded to
/// Wingman via `/api/uploadProcessed`. Caller is responsible for cleanup.
pub fn run_ei_wingman_bundle(app: &AppHandle, input: &Path) -> Result<(PathBuf, PathBuf), String> {
    let bin = ei_binary_path(app).ok_or_else(|| {
        "Elite Insights binary not found in app resources (resources/ei).".to_string()
    })?;
    let cfg = ei_html_config_path(app).ok_or_else(|| {
        "Elite Insights HTML config not found in app resources (resources/ei/Settings).".to_string()
    })?;
    if !input.exists() {
        return Err(format!("local log file does not exist: {}", input.display()));
    }
    let input_win = path_to_windows(input);
    // First run normal config to produce JSON
    if let Some(normal_cfg) = ei_config_path(app) {
        let mut cmd = Command::new(&bin);
        cmd.arg("-c").arg(path_to_windows(&normal_cfg)).arg(&input_win);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        let _ = cmd.status();
    }
    // Then run HTML config to produce HTML
    let mut cmd = Command::new(&bin);
    cmd.arg("-c").arg(path_to_windows(&cfg)).arg(&input_win);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    const EI_TIMEOUT: Duration = Duration::from_secs(120);
    let child: Child = cmd.spawn().map_err(|e| format!("failed to spawn Elite Insights: {}", e))?;
    let status = wait_child_with_timeout(child, EI_TIMEOUT)?;
    if !status.success() {
        return Err(format!("Elite Insights exited with status {}", status));
    }
    let stem = input.file_stem().map(|s| s.to_string_lossy().to_string());
    let parent = input.parent().unwrap_or_else(|| Path::new("."));
    let mut html_found: Option<PathBuf> = None;
    let mut json_found: Option<PathBuf> = None;
    if let Ok(entries) = std::fs::read_dir(parent) {
        for e in entries.flatten() {
            let p = e.path();
            let name_matches = stem.as_ref().map(|s| p.file_name().map(|n| n.to_string_lossy().contains(s.as_str())).unwrap_or(false)).unwrap_or(false);
            if !name_matches { continue; }
            if p.extension().and_then(|x| x.to_str()) == Some("html") && html_found.is_none() {
                html_found = Some(p);
            } else if (p.extension().and_then(|x| x.to_str()) == Some("json")
                || p.to_string_lossy().ends_with(".json.gz"))
                && json_found.is_none()
            {
                json_found = Some(p);
            }
        }
    }
    let html = html_found.ok_or_else(|| "Elite Insights produced no HTML.".to_string())?;
    let json = json_found.ok_or_else(|| "Elite Insights produced no JSON.".to_string())?;
    Ok((json, html))
}
/// HTML file path if it exists. `None` means the report needs to be generated.
pub fn cached_ei_html_report(app: &AppHandle, local_path: &str) -> Option<PathBuf> {
    let path = ei_html_cache_path(app, local_path);
    if path.exists() {
        Some(path)
    } else {
        None
    }
}

/// Returns the locally-parsed EI result for `permalink` if it has been cached
/// (produced at upload time). `None` means "fall back to dps.report".
pub fn cached_ei_report(app: &AppHandle, permalink: &str) -> Option<Value> {
    ei_cache_get(app, permalink)
}

/// Store a locally-parsed EI result keyed by the upload permalink.
pub fn store_ei_report(app: &AppHandle, permalink: &str, raw: Value) {
    ei_cache_put(app, permalink.to_string(), raw);
}

/// Returns the locally-parsed EI result for a local file path if it has been
/// cached during the Parsing stage. `None` means "no local data yet".
pub fn cached_local_ei_report(app: &AppHandle, file_path: &str) -> Option<Value> {
    let path = ei_cache_path_local(app, file_path);
    if path.exists() {
        if let Ok(gz) = std::fs::read(&path) {
            use std::io::Read;
            let mut decoder = flate2::read::GzDecoder::new(&gz[..]);
            let mut s = String::new();
            if decoder.read_to_string(&mut s).is_ok() {
                if let Ok(v) = serde_json::from_str::<Value>(&s) {
                    return Some(v);
                }
            }
        }
    }
    None
}

/// Store a locally-parsed EI result keyed by the source file path.
pub fn stats_cache_path(app: &AppHandle, file_path: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    file_path.hash(&mut hasher);
    let hash = hasher.finish();
    let clean = file_path.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    ei_cache_dir(app).join(format!("{}_stats_{:x}.json.gz", clean, hash))
}

pub fn load_stats_cache(app: &AppHandle, file_path: &str) -> Option<Value> {
    let path = stats_cache_path(app, file_path);
    if path.exists() {
        if let Ok(gz) = std::fs::read(&path) {
            use std::io::Read;
            let mut decoder = flate2::read::GzDecoder::new(&gz[..]);
            let mut s = String::new();
            if decoder.read_to_string(&mut s).is_ok() {
                if let Ok(v) = serde_json::from_str::<Value>(&s) {
                    return Some(v);
                }
            }
        }
    }
    None
}

pub fn store_stats_cache(app: &AppHandle, file_path: &str, data: Value) {
    let path = stats_cache_path(app, file_path);
    if let Ok(json_str) = serde_json::to_string(&data) {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        if encoder.write_all(json_str.as_bytes()).is_ok() {
            if let Ok(gz) = encoder.finish() {
                let _ = std::fs::write(path, gz);
            }
        }
    }
    // Bound the number of compact caches by log count (oldest evicted first).
    stats_cache_prune_disk(app);
}

pub fn store_local_ei_report(app: &AppHandle, file_path: &str, raw: Value) {
    let path = ei_cache_path_local(app, file_path);
    if let Ok(json_str) = serde_json::to_string(&raw) {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        if encoder.write_all(json_str.as_bytes()).is_ok() {
            if let Ok(gz) = encoder.finish() {
                let _ = std::fs::write(path, gz);
            }
        }
    }
    // Keep raw EI JSON bounded by `log_cache_max_files`. Stats payloads are
    // pruned separately by `stats_cache_max_logs` and never count here.
    let _ = crate::ei_runner::ei_cache_prune_disk(app);
}

/// Remove every local-path-keyed cache entry for a log: compact stats, raw EI
/// JSON, and cached HTML report. Used when the source log and its History entry
/// are deleted so a later re-upload cannot reuse stale parsed data.
pub fn remove_log_caches(app: &AppHandle, file_path: &str) {
    let _ = std::fs::remove_file(stats_cache_path(app, file_path));
    let _ = std::fs::remove_file(ei_cache_path_local(app, file_path));
    let _ = std::fs::remove_file(ei_html_cache_path(app, file_path));
}

/// Old Lion's Court phase derivation helpers.
///
/// Phase boundaries from actual robot HP ranges at wipe:
///   CM:    Phase1 = highest engaged HP > 60%, Phase2 = 20-60%, Phase3 = 0-20%
///   Normal: Phase1 = >80%, Phase2 = 40-80%, Phase3 = 10-40%, Phase4 = 0-10%
/// A CC/Puzzle wipe leaves all robots at 100% (none engaged) → `None`.
fn old_lions_court_phase_cm(
    vermilion: Option<f64>,
    indigo: Option<f64>,
    arsenite: Option<f64>,
) -> Option<u32> {
    let engaged = [vermilion, indigo, arsenite]
        .iter()
        .filter_map(|&h| h)
        .filter(|&h| h < 100.0)
        .collect::<Vec<_>>();
    if engaged.is_empty() {
        return None;
    }
    let max_hp = engaged.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    if max_hp > 60.0 {
        Some(1)
    } else if max_hp > 20.0 {
        Some(2)
    } else {
        Some(3)
    }
}

fn old_lions_court_phase_normal(
    vermilion: Option<f64>,
    indigo: Option<f64>,
    arsenite: Option<f64>,
) -> Option<u32> {
    let engaged = [vermilion, indigo, arsenite]
        .iter()
        .filter_map(|&h| h)
        .filter(|&h| h < 100.0)
        .collect::<Vec<_>>();
    if engaged.is_empty() {
        return None;
    }
    let max_hp = engaged.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    if max_hp > 80.0 {
        Some(1)
    } else if max_hp > 40.0 {
        Some(2)
    } else if max_hp > 10.0 {
        Some(3)
    } else {
        Some(4)
    }
}

/// Read CM/LCM from EI's per-phase flags. Only phases with
/// `phaseType == "Encounter"` carry authoritative mode flags (see
/// GW2EIJSON/JsonPhase.cs: IsCM / IsLegendaryCM).
/// Returns (is_cm, is_lcm); None when EI exposes no flags.
fn ei_phase_cm_flags(ei: &Value) -> (Option<bool>, Option<bool>) {
    let mut cm: Option<bool> = None;
    let mut lcm: Option<bool> = None;
    let phases = match ei.get("phases").and_then(|v| v.as_array()) {
        Some(p) => p,
        None => return (None, None),
    };
    for phase in phases {
        if phase.get("phaseType").and_then(|v| v.as_str()) != Some("Encounter") {
            continue;
        }
        if let Some(v) = phase.get("isCM").and_then(|v| v.as_bool()) {
            cm = Some(cm.unwrap_or(false) || v);
        }
        if let Some(v) = phase.get("isLegendaryCM").and_then(|v| v.as_bool()) {
            lcm = Some(lcm.unwrap_or(false) || v);
        }
    }
    (cm, lcm)
}

/// Map a locally-parsed EI `Value` onto the log-card fields of an `UploadRecord`.
/// This is the core of "the final log card should be from EI": boss name, mode
/// (CM/LCM), kill/wipe verdict, HP left, players, duration and thumbnail are all
/// read from the authoritative local EI parse — not dps.report. Convergences are
/// excluded by the caller (dps.report does not run EI on them), so they keep
/// their existing local-EVTC card. Best-effort only: any missing field is left
/// untouched so dps.report's values (already set earlier) remain as a fallback.
pub fn enrich_record_from_ei(record: &mut crate::uploader::UploadRecord, ei: &Value) {
    eprintln!(
        "[ENRICH] Called for file={} boss={:?}",
        record.file_name, record.boss_name
    );
    let phase_count = ei
        .get("phases")
        .and_then(|v| v.as_array())
        .map(|p| p.len())
        .unwrap_or(0);
    eprintln!("[ENRICH] EI phases count: {}", phase_count);
    // Boss name: prefer the EI target's canonical name, then the fight name.
    // Dragonvoid (triggerID 43488) is special: EI's targets[0] is a per-dragon
    // NPC ("The JormagVoid"), not the encounter name. Prefer fightName so the
    // boss name stays "Harvest Temple" instead of "The JormagVoid".
    let is_dv_trigger = ei
        .get("triggerID")
        .and_then(|v| v.as_i64())
        .map(|id| id == 43488)
        .unwrap_or(false);
    let name = if is_dv_trigger {
        ei.get("fightName")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            // Strip trailing " CM" — EI reports "Harvest Temple CM" for this
            // CM-only strike, but the frontend and local parser use "Harvest Temple".
            .and_then(|s| s.strip_suffix(" CM").or(Some(s)))
            .or_else(|| ei.get("name").and_then(|v| v.as_str()))
    } else {
        ei.get("targets")
            .and_then(|t| t.as_array())
            .and_then(|arr| arr.first())
            .and_then(|t| t.get("name"))
            .and_then(|v| v.as_str())
            .or_else(|| ei.get("fightName").and_then(|v| v.as_str()))
            .or_else(|| ei.get("name").and_then(|v| v.as_str()))
    };
    if let Some(n) = name {
        if !n.is_empty() {
            let existing = record.boss_name.as_deref().unwrap_or("");
            let existing_clean: String = existing
                .to_lowercase()
                .replace(|c: char| !c.is_ascii_alphanumeric(), "");
            let new_clean: String = n
                .to_lowercase()
                .replace(|c: char| !c.is_ascii_alphanumeric(), "");
            // Only overwrite if EI's name is more specific than what we already have,
            // or if the names are unrelated (EI may have corrected a wrong local name).
            // This prevents EI from shortening e.g. "Qadim the Peerless" -> "Qadim".
            if existing_clean.is_empty()
                || new_clean.contains(&existing_clean)
                || (!existing_clean.contains(&new_clean) && existing_clean != new_clean)
            {
                record.boss_name = Some(n.to_string());
            }
        }
    }
    // EI's authoritative encounter id and parser version (diagnostics / Settings).
    // EI serializes with camelCase, so the key is `eiLogID`.
    if let Some(id) = ei.get("eiLogID").and_then(|v| v.as_i64()) {
        record.ei_log_id = Some(id);
        if record.boss_name.is_none() {
            if let Some(name) = crate::ei_ids::log_id_name(id as u32) {
                record.boss_name = Some(name.to_string());
            }
        }
    }
    if let Some(v) = ei.get("eliteInsightsVersion").and_then(|v| v.as_str()) {
        if !v.is_empty() {
            record.ei_version = Some(v.to_string());
        }
    }
    // Mode flags: EI's per-phase `isCM` / `isLegendaryCM` are authoritative —
    // they come from the real encounter logic (JsonPhase.cs). Fall back to the
    // top-level flags, then leave None so the local EVTC parser can fill it in.
    let (phase_cm, phase_lcm) = ei_phase_cm_flags(ei);
    if let Some(cm) = phase_cm {
        // EI's per-phase flags are authoritative. A true must override a stale
        // local false; a false is only used when the local value is unknown so
        // a local true (e.g. Vloxx CM) is not clobbered by a stale EI false.
        if cm || record.is_cm.is_none() {
            record.is_cm = Some(cm);
            record.cm_source = Some("ei".into());
            record.cm_verified = Some(true);
        }
    } else if let Some(cm) = ei.get("isCM").and_then(|v| v.as_bool()) {
        // Same for the top-level flag (EI often omits per-phase isCM).
        if cm || record.is_cm.is_none() {
            record.is_cm = Some(cm);
            record.cm_source = Some("ei".into());
            record.cm_verified = Some(true);
        }
    } else if record.is_cm.is_none() {
        // Last EI-side signal: a target whose species id is a known CM variant
        // (e.g. DecimaCM 26867) — see ei_ids::CM_SPECIES_IDS.
        let species_says_cm = ei
            .get("targets")
            .and_then(|t| t.as_array())
            .map(|arr| {
                arr.iter().any(|t| {
                    t.get("id")
                        .and_then(|v| v.as_i64())
                        .map(|id| crate::ei_ids::is_cm_species(id as u32))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
        if species_says_cm {
            record.is_cm = Some(true);
        }
    }
    let ei_says_lcm = phase_lcm.unwrap_or_else(|| {
        ei.get("isLegendaryCM")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    });
    let name_says_lcm = is_legendary_cm(ei);
    let local_says_lcm = record.is_lcm == Some(true);

    // LCM implies CM; set LCM when any source (EI phase flags, EI top-level,
    // fight name, local HP threshold) reports it.
    if ei_says_lcm || name_says_lcm || local_says_lcm {
        record.is_lcm = Some(true);
        if record.is_cm.is_none() {
            record.is_cm = Some(true);
        }
    }
    // Quick Play: EI does not expose a dedicated boolean. QP is detected via the
    // Quickplay Boost / Quickplay Morale instance buffs (IDs 77676, 79492), which
    // EI lists in `presentInstanceBuffs` — an array of [buffId, stacks, phaseIdx, …].
    // (The old `phases[0].mode` string check is dead code: `JsonPhase.Mode` is never
    // serialized in the EI JSON output — only in the HTML template.)
    // IMPORTANT: QP is only valid for specific strikes and fractals. Check the boss
    // name against the allowlist so we never tag a non-QP boss as Quick Play.
    let qp_buff_ids: &[u32] = crate::ei_ids::QUICK_PLAY_BUFF_IDS;
    let qp_allowed_bosses = [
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
        "captainmaitrin",
        "dagda",
        "aetherbladehideout",
        "whisperofjormag",
        "boneskinner",
        "cosmicobservatory",
        "templeoffebe",
        "cerus",          // Local EVTC parser / EI bossName returns "Cerus" for boss ID 25989
        "xunlaijadejunkyard",
        "ankka",          // Local EVTC parser / EI bossName returns "Ankka" for boss ID 23957
        "oldlionscourt",
        "kainengoverlook",
        "ministerli",
        "prototypevermilion",
        "prototypearsenite",
        "prototypeindigo",
        "prototypegold",
    ];
    let boss_clean = record
        .boss_name
        .as_deref()
        .unwrap_or("")
        .to_lowercase()
        .replace(|c: char| !c.is_ascii_alphanumeric(), "");
    if qp_allowed_bosses.contains(&boss_clean.as_str()) {
        // Only let EI fill in `is_quick_play` when the local EVTC buff-scan was
        // inconclusive (None). The local scan is authoritative for these bosses
        // — it reads the raw QP buffs directly — so we must not overwrite a
        // valid Some(true) with nothing, dropping the QP badge.
        if record.is_quick_play.is_none() {
            // Check `presentInstanceBuffs` — EI's JSON model serializes this as an
            // array of [buffId, stacks, phaseIndex, …] arrays. Look for the QP buff
            // IDs (77676 = Quickplay Boost, 79492 = Quickplay Morale).
            if let Some(buffs) = ei.get("presentInstanceBuffs").and_then(|v| v.as_array()) {
                for entry in buffs {
                    if let Some(arr) = entry.as_array() {
                        if let Some(id) = arr.first().and_then(|v| v.as_u64()) {
                            if qp_buff_ids.contains(&(id as u32)) {
                                record.is_quick_play = Some(true);
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    // Kill/wipe verdict from EI's own success flag.
    if let Some(ok) = ei.get("success").and_then(|v| v.as_bool()) {
        record.success = Some(ok);
    }
    // HP left: EI reports `healthPercentBurned` PER target, and `targets[]`
    // includes EVERY entity (boss + adds + trash + pets). The OLD code took the
    // `max` HP-left across ALL targets, which for any boss with adds (Cerus +
    // Embodiments, most raids) picked the LEAST-damaged entity (an add sitting at
    // ~99.99%) and reported that as the boss HP — so EVERY boss showed ~99.99%.
    //
    // FIX: restrict to the REAL boss entities using dps.report's own classification
    // (`phases[0].targets`), which lists only the actual boss(es), excluding adds.
    // Among those, take the one the group actually fought (burned > 0). This matches
    // how dps.report / the EI app display boss HP. (Cerus CM, Conjured Amalgamate,
    // Twin Largos below still override with their specific per-form logic.)
    let boss_target_idxs: std::collections::HashSet<usize> = ei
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
        .unwrap_or_else(|| std::iter::once(0usize).collect());
    let mut best_hp_left: Option<f64> = None;
    if let Some(targets) = ei.get("targets").and_then(|t| t.as_array()) {
        // EI lists the encounter's main boss at targets[0], while phases[0].targets
        // also contains minions spawned during the fight. Use the main boss
        // directly so a less-damaged minion cannot replace its HP.
        let primary = if boss_target_idxs.contains(&0) {
            Some(0usize)
        } else {
            boss_target_idxs.iter().min().copied()
        };
        if let Some(idx) = primary {
            if let Some(burned) = targets
                .get(idx)
                .and_then(|t| t.get("healthPercentBurned"))
                .and_then(|v| v.as_f64())
            {
                best_hp_left = Some((100.0 - burned).max(0.0));
            }
        }
        // Fallback when the main boss target has no healthPercentBurned field.
        if best_hp_left.is_none() {
            for (idx, t) in targets.iter().enumerate() {
                if !boss_target_idxs.contains(&idx) {
                    continue; // skip adds/trash/pets
                }
                if let Some(burned) = t.get("healthPercentBurned").and_then(|v| v.as_f64()) {
                    if burned > 0.0 {
                        let hp_left = (100.0 - burned).max(0.0);
                        best_hp_left = Some(best_hp_left.map_or(hp_left, |b| b.max(hp_left)));
                    }
                }
            }
        }
        // Fallback: zero-damage wipe (no boss entity engaged) — use the first boss target.
        if best_hp_left.is_none() {
            if let Some(first_idx) = boss_target_idxs.iter().next().copied() {
                if let Some(burned) = targets
                    .get(first_idx)
                    .and_then(|t| t.get("healthPercentBurned"))
                    .and_then(|v| v.as_f64())
                {
                    best_hp_left = Some((100.0 - burned).max(0.0));
                }
            }
        }
    }
    if let Some(hp) = best_hp_left {
        record.boss_hp_left = Some(hp);
    }
    // Conjured Amalgamate (Normal + CM): split boss health into body + arms.
    // Detect by the BOSS-BODY target's presence (mode-independent: EI suffixes
    // `fightName` with " CM" in challenge mode, but the target name is always
    // "Conjured Amalgamate"). EI emits three targets — body + Right/Left Arm —
    // each with its own `healthPercentBurned`. Arms regenerate to 100% between
    // collection phases and an arm can sit above the body at wipe, so the main
    // HP line is forced to the BODY (never an arm). A fully-destroyed arm
    // reports burned >= 100 (EI's own kill judgement) -> UI shows "Killed".
    if let Some(targets) = ei.get("targets").and_then(|t| t.as_array()) {
        let hp_left_of = |name: &str| -> Option<f64> {
            targets
                .iter()
                .find(|t| t.get("name").and_then(|n| n.as_str()) == Some(name))
                .and_then(|t| t.get("healthPercentBurned").and_then(|v| v.as_f64()))
                .map(|b| (100.0 - b).max(0.0))
        };
        if let (Some(body), Some(right), Some(left)) = (
            hp_left_of("Conjured Amalgamate"),
            hp_left_of("Right Arm"),
            hp_left_of("Left Arm"),
        ) {
            record.boss_hp_left = Some(body);
            record.ca_arms = Some(crate::uploader::CAArmBreakdown {
                body_hp_left: body,
                right_arm_hp_left: right,
                left_arm_hp_left: left,
            });
        }
    }
    // Twin Largos (Normal + CM): show each twin's HP individually. Detect by the
    // EI target names `"Nikare"` / `"Kenut"` (mode-independent — `fightName`
    // carries a " CM" suffix in challenge mode, but the target names are stable).
    // A twin that was NOT engaged at wipe (phase-1/2, single-twin phase) reports
    // `healthPercentBurned` = 0, so it's left as `None` and the card shows only
    // the twin(s) actually fought. A killed twin reports burned >= 100.
    if let Some(targets) = ei.get("targets").and_then(|t| t.as_array()) {
        let hp_left_of = |name: &str| -> Option<f64> {
            targets
                .iter()
                .find(|t| {
                    t.get("name")
                        .and_then(|n| n.as_str())
                        .map_or(false, |n| n.to_lowercase().contains(&name.to_lowercase()))
                })
                .and_then(|t| t.get("healthPercentBurned").and_then(|v| v.as_f64()))
                .map(|b| (100.0 - b).max(0.0))
        };
        let nikare = hp_left_of("Nikare");
        let kenut = hp_left_of("Kenut");
        // Only populate when at least one twin was genuinely engaged (burned > 0).
        // An un-reached twin sits at burned=0 -> None, so a phase-1/2 wipe yields
        // a single populated twin; a phase-3 wipe yields both.
        if nikare.is_some() || kenut.is_some() {
            record.twin_largos = Some(crate::uploader::TwinLargosBreakdown {
                nikare_hp_left: if nikare.map_or(false, |h| h < 100.0) {
                    nikare
                } else {
                    None
                },
                kenut_hp_left: if kenut.map_or(false, |h| h < 100.0) {
                    kenut
                } else {
                    None
                },
            });
        }
    }
    // Statue of Darkness (Eyes of the Statue): show each eye's HP individually.
    // EI's real target names are "Eye of Fate" / "Eye of Judgment" (the user
    // calls them Darkness / Despair). Detect by those substrings. An eye never
    // engaged at wipe (burned = 0) is left as None; a killed eye (burned >= 100)
    // shows ~0% => "Killed".
    if let Some(targets) = ei.get("targets").and_then(|t| t.as_array()) {
        let hp_left_of = |name: &str| -> Option<f64> {
            targets
                .iter()
                .find(|t| {
                    t.get("name")
                        .and_then(|n| n.as_str())
                        .map(|n| n.to_lowercase().contains(&name.to_lowercase()))
                        .unwrap_or(false)
                })
                .and_then(|t| t.get("healthPercentBurned").and_then(|v| v.as_f64()))
                .map(|b| (100.0 - b).max(0.0))
        };
        let darkness = hp_left_of("eye of fate");
        let despair = hp_left_of("eye of judgement");
        if darkness.is_some() || despair.is_some() {
            record.eyes = Some(crate::uploader::EyeBreakdown {
                darkness_hp_left: if darkness.map_or(false, |h| h < 100.0) {
                    darkness
                } else {
                    None
                },
                despair_hp_left: if despair.map_or(false, |h| h < 100.0) {
                    despair
                } else {
                    None
                },
            });
        }
    }
    // Voice & Claw of the Fallen: show each entity's HP individually. Detect by
    // EI target names containing "voice" / "claw". An entity never engaged at
    // wipe (burned = 0) is left as None; a killed entity (burned >= 100) shows
    // ~0% => "Killed".
    if let Some(targets) = ei.get("targets").and_then(|t| t.as_array()) {
        let hp_left_of = |name: &str| -> Option<f64> {
            targets
                .iter()
                .find(|t| {
                    t.get("name")
                        .and_then(|n| n.as_str())
                        .map(|n| n.to_lowercase().contains(&name.to_lowercase()))
                        .unwrap_or(false)
                })
                .and_then(|t| t.get("healthPercentBurned").and_then(|v| v.as_f64()))
                .map(|b| (100.0 - b).max(0.0))
        };
        let voice = hp_left_of("voice");
        let claw = hp_left_of("claw");
        if voice.is_some() || claw.is_some() {
            record.voice_claw = Some(crate::uploader::VoiceClawBreakdown {
                voice_hp_left: if voice.map_or(false, |h| h < 100.0) {
                    voice
                } else {
                    None
                },
                claw_hp_left: if claw.map_or(false, |h| h < 100.0) {
                    claw
                } else {
                    None
                },
            });
        }
    }
    // Aetherblade Hideout: two phases — Captain Mai Trin (phase 1, stalls at
    // ~10%, never reaches 0) then Echo of Scarlet (phase 2, the real final boss).
    // `phases[0].targets` lists only Mai Trin, so the default boss-HP logic
    // above misses Echo entirely. Detect by target names containing "mai trin" /
    // "scarlet" (EI's real names are "Captain Mai Trin" / "Echo of Scarlet
    // Briar" — note the SPACE in "mai trin"; "maitrin" without the space is NOT
    // a substring). Show Mai Trin's HP when she was actually fought (burned > 0
    // — you wiped on phase 1); otherwise you reached phase 2, so show Echo's HP.
    // Override `boss_hp_left` with the relevant entity so the card agrees with
    // the History-tab ground truth.
    if let Some(targets) = ei.get("targets").and_then(|t| t.as_array()) {
        let hp_left_of = |name: &str| -> Option<f64> {
            targets
                .iter()
                .find(|t| {
                    t.get("name")
                        .and_then(|n| n.as_str())
                        .map(|n| n.to_lowercase().contains(&name.to_lowercase()))
                        .unwrap_or(false)
                })
                .and_then(|t| t.get("healthPercentBurned").and_then(|v| v.as_f64()))
                .map(|b| (100.0 - b).max(0.0))
        };
        let maitrin = hp_left_of("mai trin");
        let scarlet = hp_left_of("scarlet");
        if maitrin.is_some() || scarlet.is_some() {
            let maitrin_engaged = maitrin.map_or(false, |h| h < 100.0);
            let shown = if maitrin_engaged { maitrin } else { scarlet };
            if let Some(hp) = shown {
                record.boss_hp_left = Some(hp);
            }
            record.aetherblade = Some(crate::uploader::AetherbladeBreakdown {
                maitrin_hp_left: if maitrin_engaged { maitrin } else { None },
                scarlet_hp_left: if scarlet.map_or(false, |h| h < 100.0) {
                    scarlet
                } else {
                    None
                },
            });
        }
    }
    // Old Lion's Court: show each Watchknight's HP individually. Detect by EI
    // target names "Prototype Vermilion" / "Prototype Indigo" / "Prototype Arsenite".
    // A Watchknight not engaged at wipe reports burned=0 -> None; a killed
    // Watchknight reports burned>=100 -> ~0% => "Killed".
    // Phase derivation uses HP ranges:
    //   Phase 1: Vermilion engaged only (100% -> ~60%)
    //   Phase 2: Vermilion + Indigo engaged (100% -> ~60%)
    //   Phase 3: All three engaged (100% -> ~20% -> 0%)
    if let Some(targets) = ei.get("targets").and_then(|t| t.as_array()) {
        let hp_left_of = |name: &str| -> Option<f64> {
            targets
                .iter()
                .find(|t| {
                    t.get("name")
                        .and_then(|n| n.as_str())
                        .map_or(false, |n| n.to_lowercase().contains(&name.to_lowercase()))
                })
                .and_then(|t| t.get("healthPercentBurned").and_then(|v| v.as_f64()))
                .map(|b| (100.0 - b).max(0.0))
        };
        let vermilion = hp_left_of("Prototype Vermilion");
        let indigo = hp_left_of("Prototype Indigo");
        let arsenite = hp_left_of("Prototype Arsenite");
        if vermilion.is_some() || indigo.is_some() || arsenite.is_some() {
            // Phase boundaries differ by mode.
            // CM:    Phase1 = 100→60, Phase2 = 60→20, Phase3 = 20→0
            // Normal: Phase1 = 100→80, Phase2 = 80→40, Phase3 = 40→10, Phase4 = 10→0
            let is_cm = record.is_cm.unwrap_or(false);
            let phase = if is_cm {
                old_lions_court_phase_cm(vermilion, indigo, arsenite)
            } else {
                old_lions_court_phase_normal(vermilion, indigo, arsenite)
            };
            record.old_lions_court = Some(crate::uploader::OldLionsCourtBreakdown {
                phase,
                cc_wipe: false,
                vermilion_hp_left: if vermilion.map_or(false, |h| h < 100.0) {
                    vermilion
                } else {
                    None
                },
                indigo_hp_left: if indigo.map_or(false, |h| h < 100.0) {
                    indigo
                } else {
                    None
                },
                arsenite_hp_left: if arsenite.map_or(false, |h| h < 100.0) {
                    arsenite
                } else {
                    None
                },
            });
        }
    }
    // Kaineng Overlook: extract phase timeline from EI. Only show phase
    // breakdown on wipe logs — kill/success logs show the full fight chart
    // only (keeps the card compact on success).
    let is_kaineng = ei
        .get("targets")
        .and_then(|t| t.as_array())
        .map_or(false, |targets| {
            targets.iter().any(|t| {
                t.get("name")
                    .and_then(|n| n.as_str())
                    .map_or(false, |name| {
                        let n = name.to_lowercase();
                        n.contains("enforcer")
                            || n.contains("mindblade")
                            || n.contains("ritualist")
                            || n.contains("mech rider")
                            || n.contains("sniper")
                    })
            })
        });
    if is_kaineng && record.success != Some(true) {
        if let Some(phases) = ei.get("phases").and_then(|v| v.as_array()) {
            let mut kai_phases: Vec<crate::evtc_parser::KainengPhase> = Vec::new();
            let mut boss_phase_count = 0;
            for phase in phases {
                let name = phase.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let success = phase.get("success").and_then(|v| v.as_bool());
                // Skip breakbar-only phases
                let is_breakbar = phase
                    .get("breakbarPhase")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if is_breakbar {
                    continue;
                }
                // Populate targets first so we can determine the phase type by content
                let mut targets: Vec<crate::evtc_parser::KainengTarget> = Vec::new();
                if let Some(phase_targets) = phase.get("targets").and_then(|v| v.as_array()) {
                    for target_idx_val in phase_targets.iter() {
                        let target_idx = target_idx_val.as_u64().unwrap_or(0) as usize;
                        if let Some(target) = ei
                            .get("targets")
                            .and_then(|t| t.as_array())
                            .and_then(|t| t.get(target_idx))
                        {
                            let target_name =
                                target.get("name").and_then(|v| v.as_str()).unwrap_or("");
                            // Use healthPercentBurned consistently (always 0-100 scale).
                            // Note: hpLeftPercent is unreliable - can be HP burned or HP left
                            // depending on encounter/version. healthPercentBurned is authoritative.
                            let burned = target
                                .get("healthPercentBurned")
                                .and_then(|v| v.as_f64())
                                .unwrap_or(0.0);
                            let hp_left = if burned > 0.0 && burned < 99.0 {
                                Some((100.0 - burned).max(0.0))
                            } else {
                                None
                            };
                            // Killed if HP burned >= 99%
                            let killed = burned >= 99.0;
                            let key = target_name
                                .to_lowercase()
                                .replace(|c: char| !c.is_ascii_alphanumeric(), "");
                            let icon = match key.as_str() {
                                "ministerli" => "ministerli",
                                "theenforcer" => "theenforcerer",
                                "themindblade" => "mindblade",
                                "theritualist" => "ritualist",
                                "themechrider" => "themechrider",
                                "thesniper" => "sniper",
                                _ => "unknown",
                            };
                            targets.push(crate::evtc_parser::KainengTarget {
                                key,
                                name: target_name.to_string(),
                                icon: icon.to_string(),
                                hp_left,
                                killed,
                            });
                        }
                    }
                }
                // Skip phases with > 3 targets (EI's initial summary phase)
                if targets.len() > 3 {
                    continue;
                }
                // Skip phases where no target has been engaged (all burned == 0)
                let any_engaged = targets.iter().any(|t| t.hp_left.is_some() || t.killed);
                if !any_engaged {
                    continue;
                }
                // Determine phase type and display name by examining targets
                let has_minister_li = targets.iter().any(|t| t.key.contains("ministerli"));
                let has_enforcer = targets.iter().any(|t| t.key.contains("enforcer"));
                let has_mech_rider = targets.iter().any(|t| t.key.contains("mechrider"));
                let has_sniper = targets.iter().any(|t| t.key.contains("sniper"));
                let has_ritualist = targets.iter().any(|t| t.key.contains("ritualist"));
                let has_mindblade = targets.iter().any(|t| t.key.contains("mindblade"));
                let display_name = if has_enforcer && has_mindblade && has_ritualist {
                    "Phase 2: The Enforcer, Mindblade, and Ritualist".to_string()
                } else if has_mech_rider || has_sniper {
                    "Phase 4: The Mech Rider and Sniper".to_string()
                } else if has_minister_li {
                    boss_phase_count += 1;
                    match boss_phase_count {
                        1 => "Phase 1: Minister Li".to_string(),
                        2 => "Phase 3: Minister Li".to_string(),
                        3 => "Phase 5: Minister Li".to_string(),
                        n => format!("Phase {}: Minister Li", n * 2 - 1),
                    }
                } else {
                    name.to_string()
                };
                let phase_type = if has_enforcer || has_mech_rider || has_sniper {
                    "split".to_string()
                } else {
                    "boss".to_string()
                };
                kai_phases.push(crate::evtc_parser::KainengPhase {
                    phase_type,
                    name: display_name,
                    success,
                    targets,
                });
            }
            if !kai_phases.is_empty() {
                record.kaineng_phases = Some(kai_phases);
            }
        }
    }
    // Duration: Elite Insights' own display uses `durationMS` (the trimmed fight
    // time), not timeEnd-timeStart (the full log span). Use the shared helper so
    // the card matches what dps.report / the local EI app show.
    if let Some(d) = ei_fight_duration(ei) {
        if d > 0.0 {
            record.duration = Some(d);
        }
    }
    // Thumbnail (boss portrait) from EI's fightIcon. Only accept the external
    // icon as a fallback — the local parser ships its own icon set and the
    // frontend prefers local assets. Overwrite only when no local icon was
    // already set (e.g. a brand-new boss we don't have a PNG for yet).
    if record.boss_icon.is_none() {
        if let Some(icon) = ei.get("fightIcon").and_then(|v| v.as_str()) {
            if !icon.is_empty() {
                record.boss_icon = Some(icon.to_string());
            }
        }
    }
    // Players: map EI players[] -> PlayerInfo (account/group/profession). Roles
    // stay empty (unknown) — the card only shows group size + names.
    if let Some(players) = ei.get("players").and_then(|p| p.as_array()) {
        if !players.is_empty() {
            let mut mapped: Vec<crate::uploader::PlayerInfo> = Vec::with_capacity(players.len());
            for p in players {
                let account = p
                    .get("account")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let display = p
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or(account.as_str())
                    .to_string();
                let prof_name = p.get("profession").and_then(|v| v.as_str()).unwrap_or("");
                mapped.push(crate::uploader::PlayerInfo {
                    display_name: display,
                    account,
                    profession: crate::uploader::profession_id(prof_name),
                    elite_spec: 0,
                    subgroup: p.get("group").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                    role: String::new(),
                    dps: None,
                    cleave_dps: None,
                });
            }
            record.players = Some(mapped);
            record.num_players = Some(record.players.as_ref().map(|p| p.len() as u32).unwrap_or(0));
        }
    }
    // Ura CM/LCM: detect health regeneration phase (AHR = After Health Regeneration).
    // EI creates a "Healed" sub-phase when Ura crosses 1% HP and regenerates.
    let is_ura = record.boss_name.as_deref().map_or(false, |name| {
        let n = name.to_lowercase();
        // Ura boss names: "Ura", "Godscream Ura" (CM), "Ura, the Steamshrieker" (Normal)
        n.contains("ura") && (n.contains("steamshrieker") || n == "ura" || n.contains("godscream"))
    });

    eprintln!(
        "[AHR_DEBUG] Checking AHR for boss={:?}, is_ura={}, phases={}",
        record.boss_name, is_ura, phase_count
    );
    if is_ura {
        let phase_names: Vec<String> = ei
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
            "[AHR_DEBUG] boss={:?} is_ura={} is_cm={:?} is_lcm={:?} phase_names={:?}",
            record.boss_name, is_ura, record.is_cm, record.is_lcm, phase_names
        );
    }

    if is_ura && (record.is_cm == Some(true) || record.is_lcm == Some(true)) {
        // Detect Ura health regeneration (AHR badge).
        // EI creates phases when Ura crosses 1% HP and regenerates:
        // - "100% - 1%" / "Healed" sub-phases (created when Determined895 is detected)
        // - "70% - 1%" in CM (vs "70% - 0%" in NM) — indicates boss went to 1% without dying
        // In CM mode, any phase name with "70% - 1%" means the boss was healed from 1%.
        let has_healed_phase = ei
                    .get("phases")
                    .and_then(|v| v.as_array())
                    .map_or(false, |phases| {
                        phases.iter().any(|p| {
                            let name = p.get("name").and_then(|n| n.as_str()).unwrap_or("");
                            name == "100% - 1%"
                                || name.contains("100% - 1%")
                                || name == "Healed"
                                || name.to_lowercase().contains("healed")
                                || (name.contains("100%") && name.contains("1%"))
                        })
                    });
        eprintln!("[AHR_DEBUG] has_healed_phase={}", has_healed_phase);
        if has_healed_phase {
            record.ura_health_regen = Some("AHR".to_string());
            eprintln!("[AHR_DEBUG] ✓ Set AHR badge for {:?}", record.boss_name);
        } else {
            eprintln!(
                "[AHR_DEBUG] ✗ No healed phase found for {:?}",
                record.boss_name
            );
        }
    } else if is_ura {
        eprintln!(
            "[AHR_DEBUG] ✗ Skipped: is_cm={:?} is_lcm={:?}",
            record.is_cm, record.is_lcm
        );
    }
}

/// Upload-time hook: run the bundled EI on the local `.evtc` we just uploaded,
/// cache the result keyed by permalink, and return the parsed `Value` so the
/// caller can enrich the in-flight card (boss/mode/kill/HP/players/duration/
/// thumbnail) and persist it. Best-effort — any failure (no .NET runtime, parse
/// error) returns `Err` and the caller keeps dps.report as the card source.
/// The function intentionally does NOT take `&mut record`: it runs inside an
/// async task while the upload flow still mutates `record`, so the caller must
/// enrich a clone and emit/persist from there.
/// Extract the fight duration (in seconds) from an EI / dps.report JSON payload.
///
/// `timeEnd - timeStart` is the *whole log/instance span* (includes the dead
/// time before the squad engages and after the boss dies) and is NOT what EI's
/// own UI shows. Elite Insights exposes the trimmed *fight* duration under
/// `durationMS` (milliseconds) and `duration` ("05m 57s 531ms"). Those match
/// the number dps.report / the local EI app display, so they are the source of
/// truth. Prefer `durationMS`; fall back to parsing the `duration` string; only
/// as a last resort diff timeStart/timeEnd (the log span).
pub fn ei_fight_duration(ei: &Value) -> Option<f64> {
    if let Some(ms) = ei.get("durationMS").and_then(|v| v.as_f64()) {
        if ms > 0.0 {
            return Some(ms / 1000.0);
        }
    }
    if let Some(s) = ei.get("duration").and_then(|v| v.as_str()) {
        if let Some(secs) = parse_duration_string(s) {
            if secs > 0.0 {
                return Some(secs);
            }
        }
    }
    // Last-resort fallback: log span (timeEnd - timeStart).
    fn parse(s: &str) -> Option<f64> {
        let core = s.trim().rsplit_once(' ').map(|(d, _tz)| d).unwrap_or(s);
        let dt = chrono::NaiveDateTime::parse_from_str(core, "%Y-%m-%d %H:%M:%S").ok()?;
        Some(dt.and_utc().timestamp() as f64)
    }
    let start = ei
        .get("timeStart")
        .and_then(|v| v.as_str())
        .and_then(parse)?;
    let end = ei.get("timeEnd").and_then(|v| v.as_str()).and_then(parse)?;
    let d = end - start;
    if d > 0.0 {
        Some(d)
    } else {
        None
    }
}

/// Parse EI's `duration` string ("05m 57s 531ms", "1h 02m 03s", "12s 345ms", …)
/// into seconds. Returns None if it can't find any time component.
fn parse_duration_string(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut total = 0.0_f64;
    let mut found = false;
    // hours
    if let Some(c) = s.split("h").next() {
        if let Ok(h) = c.trim().parse::<f64>() {
            total += h * 3600.0;
            found = true;
        }
    }
    // minutes (segment between 'h' and 'm', or leading if no 'h')
    let after_h = s.split("h").last().unwrap_or(s);
    if let Some(c) = after_h.split("m").next() {
        if let Ok(m) = c.trim().parse::<f64>() {
            total += m * 60.0;
            found = true;
        }
    }
    // seconds (segment between 'm' and 's', or leading if neither 'h' nor 'm')
    let after_m = after_h.split("m").last().unwrap_or(after_h);
    if let Some(c) = after_m.split("s").next() {
        if let Ok(sec) = c.trim().parse::<f64>() {
            total += sec;
            found = true;
        }
    }
    if found {
        Some(total)
    } else {
        None
    }
}

/// native path; under MSYS the `//c/...` form is rejected by the EI `.exe`, so
/// we normalize to `C:\...`. No-op safe on non-Windows.
fn path_to_windows(p: &Path) -> String {
    let s = p.to_string_lossy().to_string();
    if let Some(rest) = s.strip_prefix("//") {
        // //c/Users/... -> C:\Users\...
        let mut parts = rest.splitn(2, '/');
        let drive = parts.next().unwrap_or("c");
        let tail = parts.next().unwrap_or("");
        return format!("{}:\\{}", drive.to_ascii_uppercase(), tail.replace('/', "\\"));
    }
    s.replace('/', "\\")
}

fn dirs_local_data_dir() -> Option<PathBuf> {
    // %LOCALAPPDATA% (e.g. C:\Users\<user>\AppData\Local)
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

/// Frontend-facing runtime check. Returns whether the .NET 10 Desktop Runtime
/// (needed by the bundled EI) is present, plus the download URL when missing,
/// so the UI can show a one-time, friendly setup notice.
#[derive(serde::Serialize)]
pub struct EiRuntimeStatus {
    pub available: bool,
    pub download_url: String,
}

#[tauri::command]
/// Check the EI runtime status (installed, missing, or needs update).
pub fn check_ei_runtime() -> EiRuntimeStatus {
    EiRuntimeStatus {
        available: crate::ei_runner::check_dotnet_runtime().is_ok(),
        download_url: "https://dotnet.microsoft.com/en-us/download/dotnet/10.0/runtime".to_string(),
    }
}

#[cfg(windows)]
mod ffi {
    use std::ffi::c_void;

    #[allow(non_snake_case)]
    #[repr(C)]
    pub struct StartupInfoW {
        pub cb: u32,
        pub lpReserved: *const u16,
        pub lpDesktop: *const u16,
        pub lpTitle: *const u16,
        pub dwX: u32,
        pub dwY: u32,
        pub dwXSize: u32,
        pub dwYSize: u32,
        pub dwXCountChars: u32,
        pub dwYCountChars: u32,
        pub dwFillAttribute: u32,
        pub dwFlags: u32,
        pub wShowWindow: u16,
        pub cbReserved2: u16,
        pub lpReserved2: *const u8,
        pub hStdInput: *mut c_void,
        pub hStdOutput: *mut c_void,
        pub hStdError: *mut c_void,
    }

    #[allow(non_snake_case)]
    #[repr(C)]
    pub struct ProcessInformation {
        pub hProcess: *mut c_void,
        pub hThread: *mut c_void,
        pub dwProcessId: u32,
        pub dwThreadId: u32,
    }

    extern "system" {
        pub fn CreateProcessW(
            lpApplicationName: *const u16,
            lpCommandLine: *mut u16,
            lpProcessAttributes: *const c_void,
            lpThreadAttributes: *const c_void,
            bInheritHandles: i32,
            dwCreationFlags: u32,
            lpEnvironment: *const c_void,
            lpCurrentDirectory: *const u16,
            lpStartupInfo: *const StartupInfoW,
            lpProcessInformation: *mut ProcessInformation,
        ) -> i32;

        pub fn CloseHandle(handle: *mut c_void) -> i32;
    }
}

#[cfg(windows)]
fn open_html_in_browser(html_path: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    let file_url = format!("file:///{}", html_path.replace('\\', "/"));

    // Read the default browser command line from the registry via PowerShell.
    // Uses .NET Registry API because HKCR: PSDrive is not always available.
    let ps_script = r#"$p = [Microsoft.Win32.Registry]::GetValue('HKEY_CURRENT_USER\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\http\UserChoice', 'Progid', $null); if ($p) { [Microsoft.Win32.Registry]::GetValue("HKEY_CLASSES_ROOT\$p\shell\Open\Command", "", $null) }"#;

    if let Ok(output) = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", ps_script])
        .creation_flags(0x08000000)
        .output()
    {
        let cmd_line = String::from_utf8_lossy(&output.stdout).trim().to_string();

        if !cmd_line.is_empty() {
            // Replace %1 placeholder with the file:// URL.
            let launch_cmd = if cmd_line.contains("\"%1\"") {
                cmd_line.replace("\"%1\"", &file_url)
            } else {
                cmd_line.replace("%1", &file_url)
            };

            // CreateProcessW requires a mutable wide-string buffer.
            let mut wide: Vec<u16> = OsStr::new(&launch_cmd)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();

            let si = ffi::StartupInfoW {
                cb: std::mem::size_of::<ffi::StartupInfoW>() as u32,
                lpReserved: std::ptr::null(),
                lpDesktop: std::ptr::null(),
                lpTitle: std::ptr::null(),
                dwX: 0,
                dwY: 0,
                dwXSize: 0,
                dwYSize: 0,
                dwXCountChars: 0,
                dwYCountChars: 0,
                dwFillAttribute: 0,
                dwFlags: 0,
                wShowWindow: 1,
                cbReserved2: 0,
                lpReserved2: std::ptr::null(),
                hStdInput: std::ptr::null_mut(),
                hStdOutput: std::ptr::null_mut(),
                hStdError: std::ptr::null_mut(),
            };

            let mut pi = ffi::ProcessInformation {
                hProcess: std::ptr::null_mut(),
                hThread: std::ptr::null_mut(),
                dwProcessId: 0,
                dwThreadId: 0,
            };

            let ok = unsafe {
                ffi::CreateProcessW(
                    std::ptr::null(),
                    wide.as_mut_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                    0,
                    std::ptr::null(),
                    std::ptr::null(),
                    &si,
                    &mut pi,
                )
            };

            if ok != 0 {
                unsafe {
                    let _ = ffi::CloseHandle(pi.hProcess);
                    let _ = ffi::CloseHandle(pi.hThread);
                }
                return;
            }
        }
    }

    // Fallback: try tauri's open_url with file:// URL (works if protocol is registered).
    let _ = tauri_plugin_opener::open_url(file_url, None::<&str>);
}

#[cfg(not(windows))]
fn open_html_in_browser(html_path: &str) {
    let file_url = format!("file:///{}", html_path.replace('\\', "/"));
    let _ = tauri_plugin_opener::open_url(file_url, None::<&str>);
}

/// Generate (or fetch from cache) the EI HTML report for `file_path`, then
/// open it in the user's default browser. Returns the path used.
#[tauri::command]
pub async fn open_ei_html_report(app: AppHandle, file_path: String) -> Result<String, String> {
    if !crate::ei_runner::ei_enabled() {
        return Err("EI parsing is disabled (PORTAL_USE_EI=0).".to_string());
    }
    if crate::ei_runner::check_dotnet_runtime().is_err() {
        return Err(
            "Elite Insights needs the .NET 10 Desktop Runtime to generate reports. \
                         Install it (free) from https://dotnet.microsoft.com/en-us/download/dotnet/10.0/runtime"
                .to_string(),
        );
    }
    let input = Path::new(&file_path);
    if !input.exists() {
        return Err(format!("Local log file does not exist: {}", file_path));
    }
    // Cache hit: skip re-parsing, open the cached HTML in the browser.
    if let Some(cached) = cached_ei_html_report(&app, &file_path) {
        let s = cached.to_string_lossy().to_string();
        open_html_in_browser(&s);
        return Ok(s);
    }
    // Re-parse with the HTML config (CPU-bound .NET process — run off the async runtime).
    let app_clone = app.clone();
    let input_clone = input.to_path_buf();
    let html_path =
        tauri::async_runtime::spawn_blocking(move || run_ei_html(&app_clone, &input_clone))
            .await
            .map_err(|e| format!("spawn_blocking task failed: {}", e))?;
    let html_path = html_path?;
    // Cache for future fast re-opening.
    let cache_path = ei_html_cache_path(&app, &file_path);
    let copy_ok = std::fs::copy(&html_path, &cache_path).is_ok();
    let path_to_open = if copy_ok {
        // Remove the original EI output (now safely cached).
        let _ = std::fs::remove_file(&html_path);
        // EI may emit more than one HTML variant (e.g. with a different
        // encounter/result suffix); sweep any siblings that share this stem so
        // the source log folder stays clean.
        if let Some(stem) = input.file_stem().map(|s| s.to_string_lossy().to_string()) {
            if let Some(parent) = input.parent() {
                if let Ok(entries) = std::fs::read_dir(parent) {
                    for e in entries.flatten() {
                        let p = e.path();
                        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
                        let is_ei_output = ext == "html" || ext == "log" || ext == "json";
                        if is_ei_output
                            && p
                                .file_name()
                                .map(|n| n.to_string_lossy().starts_with(&stem))
                                .unwrap_or(false)
                        {
                            let _ = std::fs::remove_file(&p);
                        }
                    }
                }
            }
        }
        cache_path
    } else {
        // Cache write failed — open the original output directly.
        html_path
    };
    ei_html_cache_prune_disk(&app);
    let s = path_to_open.to_string_lossy().to_string();
    open_html_in_browser(&s);
    Ok(s)
}

/// Delete all cached EI HTML report files from disk. Returns the count removed.
#[tauri::command]
pub async fn clear_ei_html_cache(app: AppHandle) -> Result<usize, String> {
    let dir = ei_html_cache_dir(&app);
    let mut count = 0;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("html") {
                if std::fs::remove_file(&p).is_ok() {
                    count += 1;
                }
            }
        }
    }
    Ok(count)
}

/// Returns (total_bytes, file_count) of the EI HTML report cache.
#[tauri::command]
pub async fn get_ei_html_cache_info(app: AppHandle) -> Result<(u64, usize), String> {
    let dir = ei_html_cache_dir(&app);
    let mut count = 0usize;
    let mut size = 0u64;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("html") {
                if let Ok(meta) = std::fs::metadata(&p) {
                    count += 1;
                    size += meta.len();
                }
            }
        }
    }
    Ok((size, count))
}

/// Prune the HTML cache to the configured `html_cache_max_files` cap.
/// Called when the user changes the slider in Settings.
#[tauri::command]
pub async fn prune_ei_html_cache(app: AppHandle) -> Result<(), String> {
    ei_html_cache_prune_disk(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stats_cache_name_matches_payloads() {
        assert!(is_stats_cache_name("foo_stats_9bc3890d34cd4576.json.gz"));
        assert!(is_stats_cache_name("D__ArcLogs_x__zevtc_stats_3480a7994329e18b.json.gz"));
        assert!(!is_stats_cache_name("foo_ei_123.json.gz"));
        assert!(!is_stats_cache_name("foo_stats_.json.gz"));
        assert!(!is_stats_cache_name("foo_stats_zzz.json.gz"));
    }

    #[test]
    fn boss_hp_uses_main_boss_not_summoned_minions() {
        // A minion in the phase target list has taken less damage than the boss;
        // the card must show the boss's remaining HP.
        let ei = json!({
            "bossName": "Main Boss",
            "success": false,
            "phases": [{"targets": [0, 1]}],
            "targets": [
                {"name": "Main Boss", "id": 22006, "healthPercentBurned": 92.95},
                {"name": "Summoned Minion", "id": -3, "healthPercentBurned": 87.38}
            ]
        });
        let mut record = crate::uploader::UploadRecord::default();
        record.boss_name = Some("Main Boss".to_string());
        enrich_record_from_ei(&mut record, &ei);
        assert!((record.boss_hp_left.unwrap() - 7.05).abs() < 0.01);
    }

    #[test]
    fn boss_hp_untouched_boss_is_100_even_when_an_add_was_damaged() {
        // An untouched boss stays at 100% even when a minion took damage.
        let ei = json!({
            "bossName": "Main Boss",
            "success": false,
            "phases": [{"targets": [0, 1]}],
            "targets": [
                {"name": "Main Boss", "id": 20934, "healthPercentBurned": 0.0},
                {"name": "Summoned Minion", "id": 21285, "healthPercentBurned": 21.2}
            ]
        });
        let mut record = crate::uploader::UploadRecord::default();
        record.boss_name = Some("Main Boss".to_string());
        enrich_record_from_ei(&mut record, &ei);
        assert_eq!(record.boss_hp_left, Some(100.0));
    }

    #[test]
    fn ei_phases_populate_kaineng_phases() {
        let ei = json!({
            "bossName": "Kaineng Overlook",
            "phases": [
                {"name": "Phase 1", "success": true, "targets": [0]},
                {"name": "Split Phase 1", "success": false, "targets": [1, 2, 3]},
                {"name": "Phase 2", "success": false, "targets": [0]}
            ],
            "targets": [
                {"name": "Minister Li", "healthPercentBurned": 33.0},
                {"name": "The Enforcer", "healthPercentBurned": 100.0},
                {"name": "The Mindblade", "healthPercentBurned": 100.0},
                {"name": "The Ritualist", "healthPercentBurned": 50.0}
            ]
        });
        let mut record = crate::uploader::UploadRecord::default();
        record.boss_name = Some("Kaineng Overlook".to_string());
        enrich_record_from_ei(&mut record, &ei);
        let phases = record.kaineng_phases.expect("should have phases");
        assert_eq!(phases.len(), 3);
        assert_eq!(phases[0].phase_type, "boss");
        assert!(phases[0].success.unwrap()); // Phase 1 completed
        assert_eq!(phases[1].phase_type, "split");
        assert!(!phases[1].success.unwrap()); // Split Phase 1 failed
        assert_eq!(phases[1].targets.len(), 3);
        assert_eq!(phases[1].targets[2].key, "theritualist");
        assert_eq!(phases[1].targets[2].hp_left, Some(50.0));
    }

    #[test]
    fn ei_phase_cm_flags_reads_encounter_phases_only() {
        // Only PhaseType == "Encounter" phases carry authoritative flags.
        let ei = json!({
            "phases": [
                {"name": "Full Fight", "phaseType": "TimeFrame", "isCM": false},
                {"name": "Ura", "phaseType": "Encounter", "isCM": true, "isLegendaryCM": true}
            ]
        });
        let (cm, lcm) = ei_phase_cm_flags(&ei);
        assert_eq!(cm, Some(true));
        assert_eq!(lcm, Some(true));
    }

    #[test]
    fn ei_phase_cm_flags_none_when_no_encounter_phase() {
        let ei = json!({
            "phases": [
                {"name": "Full Fight", "phaseType": "TimeFrame", "isCM": true}
            ]
        });
        assert_eq!(ei_phase_cm_flags(&ei), (None, None));
    }

    #[test]
    fn enrich_reads_ei_log_id_camel_case() {
        // EI serializes with camelCase: the key is `eiLogID`, not `EILogID`.
        let ei = json!({
            "bossName": "Nexus of Eternity",
            "eiLogID": 263682,
            "eliteInsightsVersion": "3.33.0.0"
        });
        let mut record = crate::uploader::UploadRecord::default();
        enrich_record_from_ei(&mut record, &ei);
        assert_eq!(record.ei_log_id, Some(263682));
        assert_eq!(record.ei_version.as_deref(), Some("3.33.0.0"));
    }

    #[test]
    fn enrich_prefers_ei_phase_cm_over_local_false() {
        // Local parse said Normal (Some(false)); EI phase flags say CM.
        let ei = json!({
            "bossName": "Godscream Ura",
            "phases": [
                {"name": "Ura", "phaseType": "Encounter", "isCM": true, "isLegendaryCM": false}
            ]
        });
        let mut record = crate::uploader::UploadRecord::default();
        record.boss_name = Some("Godscream Ura".to_string());
        record.is_cm = Some(false);
        enrich_record_from_ei(&mut record, &ei);
        assert_eq!(record.is_cm, Some(true));
        assert_eq!(record.is_lcm, None);
    }

    #[test]
    fn enrich_top_level_cm_overrides_local_false() {
        // EI exposes the mode only at the top level; the Encounter phase has no
        // isCM key. A stale local false must not block the authoritative EI value.
        let ei = json!({
            "bossName": "MAMA",
            "isCM": true,
            "phases": [
                {"name": "Full Fight", "phaseType": "Encounter"},
                {"name": "Phase 1", "phaseType": "SubPhase"}
            ]
        });
        let mut record = crate::uploader::UploadRecord::default();
        record.boss_name = Some("MAMA".to_string());
        record.is_cm = Some(false);
        enrich_record_from_ei(&mut record, &ei);
        assert_eq!(record.is_cm, Some(true));
        assert_eq!(record.cm_source.as_deref(), Some("ei"));
        assert_eq!(record.cm_verified, Some(true));
    }

    #[test]
    fn enrich_ei_false_does_not_clobber_local_true() {
        // EI false can be stale for newer bosses (e.g. Vloxx CM); a local true
        // must survive when EI only reports false.
        let ei = json!({
            "bossName": "Vloxx",
            "isCM": false,
            "phases": [
                {"name": "Full Fight", "phaseType": "Encounter"}
            ]
        });
        let mut record = crate::uploader::UploadRecord::default();
        record.boss_name = Some("Vloxx".to_string());
        record.is_cm = Some(true);
        enrich_record_from_ei(&mut record, &ei);
        assert_eq!(record.is_cm, Some(true));
    }

    #[test]
    fn test_ura_no_ahr_without_healed_phase() {
        // CM logs that reach 40% but never heal (no Determined895 "Healed" phase)
        // must NOT be flagged AHR. "70% - 1%" / "40% - 1%" are ordinary CM phase
        // names and do not imply regeneration.
        let ei = json!({
            "bossName": "Godscream Ura",
            "phases": [
                {"name": "Full Fight", "success": true, "targets": [0]},
                {"name": "100% - 70%", "success": true, "targets": [0]},
                {"name": "70% - 1%", "success": true, "targets": [0]},
                {"name": "40% - 1%", "success": true, "targets": [0]}
            ]
        });
        let mut record = crate::uploader::UploadRecord::default();
        record.boss_name = Some("Godscream Ura".to_string());
        record.is_cm = Some(true);
        enrich_record_from_ei(&mut record, &ei);
        assert_eq!(record.ura_health_regen, None);
    }

    #[test]
    fn test_ura_ahr_detection_with_100_1_and_healed_phases() {
        // Traditional case where Determined895 IS detected and "100% - 1%" + "Healed" exist.
        let ei = json!({
            "bossName": "Godscream Ura",
            "phases": [
                {"name": "Full Fight", "success": true, "targets": [0]},
                {"name": "100% - 1%", "success": true, "targets": [0]},
                {"name": "Healed", "success": true, "targets": [0]}
            ]
        });
        let mut record = crate::uploader::UploadRecord::default();
        record.boss_name = Some("Godscream Ura".to_string());
        record.is_cm = Some(true);
        enrich_record_from_ei(&mut record, &ei);
        assert_eq!(record.ura_health_regen, Some("AHR".to_string()));
    }

    #[test]
    fn test_ura_no_ahr_in_nm() {
        // Normal mode uses "70% - 0%" not "70% - 1%", so no AHR.
        let ei = json!({
            "bossName": "Ura, the Steamshrieker",
            "phases": [
                {"name": "Full Fight", "success": true, "targets": [0]},
                {"name": "100% - 70%", "success": true, "targets": [0]},
                {"name": "70% - 0%", "success": false, "targets": [0]}
            ]
        });
        let mut record = crate::uploader::UploadRecord::default();
        record.boss_name = Some("Ura, the Steamshrieker".to_string());
        record.is_cm = None;
        record.is_lcm = None;
        enrich_record_from_ei(&mut record, &ei);
        assert_eq!(record.ura_health_regen, None);
    }

    #[test]
    fn test_qp_not_overwritten_by_ei_when_local_set() {
        // Local EVTC buff-scan already detected QP (Some(true)). EI enrich
        // must NOT overwrite it — even if EI's presentInstanceBuffs also
        // contains the QP buffs, the local result is authoritative.
        let ei = json!({
            "bossName": "Whisper of Jormag",
            "presentInstanceBuffs": [[77676, 1, 0]]
        });
        let mut record = crate::uploader::UploadRecord::default();
        record.boss_name = Some("Whisper of Jormag".to_string());
        record.is_quick_play = Some(true); // local parse detected QP buffs
        enrich_record_from_ei(&mut record, &ei);
        assert_eq!(
            record.is_quick_play,
            Some(true),
            "EI must not overwrite a correct local QP detection"
        );
    }

    #[test]
    fn test_qp_filled_by_ei_when_local_none() {
        // Local parse was inconclusive (None) for a QP-eligible boss.
        // EI's presentInstanceBuffs should contain the QP buff IDs and fill it in.
        let ei = json!({
            "bossName": "Captain Mai Trin",
            "presentInstanceBuffs": [[77676, 1, 0]]
        });
        let mut record = crate::uploader::UploadRecord::default();
        record.boss_name = Some("Captain Mai Trin".to_string());
        record.is_quick_play = None;
        enrich_record_from_ei(&mut record, &ei);
        assert_eq!(
            record.is_quick_play,
            Some(true),
            "EI should fill in QP when local parse was inconclusive"
        );
    }

    #[test]
    fn test_qp_not_set_for_non_qp_boss() {
        // A non-QP boss (e.g. Harvest Temple) should never get is_quick_play
        // set from EI's presentInstanceBuffs, even if the buffs are present.
        let ei = json!({
            "bossName": "The Dragonvoid",
            "presentInstanceBuffs": [[77676, 1, 0]]
        });
        let mut record = crate::uploader::UploadRecord::default();
        record.boss_name = Some("The Dragonvoid".to_string());
        record.is_quick_play = None;
        enrich_record_from_ei(&mut record, &ei);
        assert_eq!(
            record.is_quick_play, None,
            "Non-QP bosses must not get QP flag from EI"
        );
    }
}

/// Sweep leftover Elite Insights `.log` and `.html` files created next to logs.
/// Only deletes a sidecar when a matching `.evtc`/`.zevtc` sibling exists.
pub fn cleanup_leftover_ei_files(root: &std::path::Path) {
    fn walk(dir: &std::path::Path) {
        let Ok(entries) = std::fs::read_dir(dir) else { return; };
        let mut has_ev = false;
        let mut sidecars: Vec<std::path::PathBuf> = Vec::new();
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p);
                continue;
            }
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
            if ext == "evtc" || ext == "zevtc" {
                has_ev = true;
            } else if ext == "log" || ext == "html" {
                sidecars.push(p);
            }
        }
        // Only clean sidecars in folders that contain evtc/zevtc files,
        // so we never touch unrelated user files.
        if has_ev {
            for p in sidecars {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    if root.is_dir() { walk(root); }
}

