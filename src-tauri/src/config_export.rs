//! Portable Settings export/import envelope.
//!
//! Everyday settings saves still keep the full AppConfig compact in config.json.
//! This module is used only by the explicit export/import commands: it reads the
//! Folders, Feed, deleted-path, and min-fight stores from SQLite and writes them
//! back together, so a copy does not depend on stale JSON mirrors.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::db_normalization::{FeedEntryPayload, MinFightSkipRecord};

pub const SETTINGS_EXPORT_FORMAT: &str = "portal-protocol-settings";
pub const SETTINGS_EXPORT_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsExport {
    pub format: String,
    pub version: u32,
    /// Settings only. Folders/subfolders/squad plans are deliberately excluded;
    /// the authoritative copies live in `folders` below.
    pub settings: crate::config::AppConfig,
    pub folders: Vec<crate::config::SavedSession>,
    pub feed: Vec<FeedEntryPayload>,
    pub deleted_paths: Vec<String>,
    pub min_fight_skips: Vec<MinFightSkipRecord>,
}

#[derive(Debug)]
pub enum ImportPayload {
    V2(SettingsExport),
    Legacy(crate::config::AppConfig),
}

#[derive(Debug, Clone)]
pub struct ImportReport {
    pub legacy: bool,
    pub folders: usize,
    pub feed: usize,
    pub deleted_paths: usize,
    pub min_fight_skips: usize,
    pub backup: PathBuf,
}

/// Remove the embedded folder/squad mirrors from an exported AppConfig.
pub fn sanitize_export_settings(settings: &mut crate::config::AppConfig) {
    settings.sessions.clear();
    settings.squad_plans.clear();
}

/// Build a v2 export from the current on-disk stores.
///
/// When the shelf migration has not run, fall back to the old full-config export
/// so old installs keep working. The fallback is still a valid AppConfig and is
/// parsed as `ImportPayload::Legacy`.
pub fn build_settings_export(app: &AppHandle) -> Result<String, String> {
    let migrated = crate::db_normalization::shelf_is_migrated(app)?;
    if !migrated {
        let config = crate::config::load_config(app);
        return serde_json::to_string_pretty(&config).map_err(|e| e.to_string());
    }

    let mut settings = crate::config::load_config(app);
    sanitize_export_settings(&mut settings);

    let folders = crate::db_normalization::load_sessions_db(app)?
        .ok_or_else(|| "Folders store is unavailable".to_string())?;
    let feed: Vec<FeedEntryPayload> = crate::db_normalization::load_feed_entries_db(app)?
        .unwrap_or_default()
        .into_iter()
        .map(|entry| FeedEntryPayload {
            file_path: entry.file_path,
            record: entry.record,
        })
        .collect();
    let deleted = crate::db_normalization::load_deleted_paths_db(app)?
        .unwrap_or_default();
    let min_fight_skips = crate::db_normalization::load_min_fight_skip_records_db(app)?
        .unwrap_or_default();

    let export = SettingsExport {
        format: SETTINGS_EXPORT_FORMAT.to_string(),
        version: SETTINGS_EXPORT_VERSION,
        settings,
        folders,
        feed,
        deleted_paths: deleted.into_iter().collect(),
        min_fight_skips,
    };
    serde_json::to_string_pretty(&export).map_err(|e| e.to_string())
}

/// Parse either the v2 envelope or a legacy full AppConfig export.
pub fn parse_settings_export(content: &str) -> Result<ImportPayload, String> {
    let value: serde_json::Value = serde_json::from_str(content)
        .map_err(|e| format!("Not a valid settings file: {e}"))?;

    if value.get("format").and_then(|v| v.as_str()) == Some(SETTINGS_EXPORT_FORMAT) {
        let export: SettingsExport = serde_json::from_value(value)
            .map_err(|e| format!("Invalid settings export: {e}"))?;
        if export.version != SETTINGS_EXPORT_VERSION {
            return Err(format!(
                "Unsupported settings export version {} (expected {})",
                export.version, SETTINGS_EXPORT_VERSION
            ));
        }
        return Ok(ImportPayload::V2(export));
    }

    let settings: crate::config::AppConfig = serde_json::from_value(value)
        .map_err(|e| format!("Not a valid settings file: {e}"))?;
    Ok(ImportPayload::Legacy(settings))
}

/// Apply an export. v2 writes Folders/Feed/deleted paths/min-fight skips in one
/// SQLite transaction, then writes settings without the folder/squad mirrors.
/// Legacy configs use the old full-config writer.
pub fn apply_settings_export(
    app: &AppHandle,
    payload: &ImportPayload,
) -> Result<ImportReport, String> {
    let backup = backup_for_import(app)?;

    match payload {
        ImportPayload::V2(export) => {
            if !crate::db_normalization::shelf_is_migrated(app)? {
                return Err(
                    "This export is v2, but this install has not migrated to the Folders/Feed SQL stores"
                        .to_string(),
                );
            }

            let deleted: HashSet<String> = export
                .deleted_paths
                .iter()
                .map(|path| crate::config::normalize_path(path))
                .collect();

            let mut conn = crate::db::open_db(app)?;
            crate::db_normalization::ensure_shelf_tables(&conn)
                .map_err(|e| e.to_string())?;
            crate::db_normalization::replace_all_shelf_conn(
                &mut conn,
                &export.folders,
                &export.feed,
                &deleted,
                &export.min_fight_skips,
            )?;

            let mut settings = export.settings.clone();
            sanitize_export_settings(&mut settings);
            crate::config::save_config_scoped(app, &settings, false)?;

            Ok(ImportReport {
                legacy: false,
                folders: export.folders.len(),
                feed: export.feed.len(),
                deleted_paths: export.deleted_paths.len(),
                min_fight_skips: export.min_fight_skips.len(),
                backup,
            })
        }
        ImportPayload::Legacy(config) => {
            crate::config::save_config(app, config)?;
            Ok(ImportReport {
                legacy: true,
                folders: 0,
                feed: 0,
                deleted_paths: 0,
                min_fight_skips: 0,
                backup,
            })
        }
    }
}

/// Copy the files a v2 import could touch into a timestamped backup directory.
pub fn backup_for_import(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = crate::config::get_config_dir(app);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let backup = dir.join(format!("backups/import-{stamp}"));
    fs::create_dir_all(&backup).map_err(|e| format!("Create backup directory failed: {e}"))?;

    for name in [
        "config.json",
        "history.db",
        "history.db-wal",
        "history.db-shm",
        "history.db-journal",
        "feed.json",
        "deleted_paths.json",
        "min_fight_skipped.json",
    ] {
        let src = dir.join(name);
        if src.exists() {
            fs::copy(&src, backup.join(name))
                .map_err(|e| format!("Backup {name} failed: {e}"))?;
        }
    }
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_export() -> SettingsExport {
        SettingsExport {
            format: SETTINGS_EXPORT_FORMAT.to_string(),
            version: SETTINGS_EXPORT_VERSION,
            settings: crate::config::AppConfig::default(),
            folders: vec![crate::config::SavedSession {
                id: "root".to_string(),
                name: "Root".to_string(),
                color: "#ffffff".to_string(),
                logs: vec![crate::uploader::UploadRecord {
                    file_path: "D:/Logs/Root.zevtc".to_string(),
                    file_name: "Root.zevtc".to_string(),
                    status: "Completed".to_string(),
                    ..Default::default()
                }],
                subfolders: None,
            }],
            feed: vec![
                FeedEntryPayload {
                    file_path: "D:/Logs/Feed.zevtc".to_string(),
                    record: Some(crate::uploader::UploadRecord {
                        file_path: "D:/Logs/Feed.zevtc".to_string(),
                        file_name: "Feed.zevtc".to_string(),
                        status: "Completed".to_string(),
                        ..Default::default()
                    }),
                },
                FeedEntryPayload {
                    file_path: "D:/Logs/Gone.zevtc".to_string(),
                    record: None,
                },
            ],
            deleted_paths: vec!["D:/Logs/Gone.zevtc".to_string()],
            min_fight_skips: vec![MinFightSkipRecord {
                path: "D:/Logs/Short.zevtc".to_string(),
                duration_sec: Some(12.5),
                limit_sec: Some(60.0),
            }],
        }
    }

    #[test]
    fn export_roundtrip_preserves_envelope() {
        let export = sample_export();
        let json = serde_json::to_string_pretty(&export).unwrap();
        match parse_settings_export(&json).unwrap() {
            ImportPayload::V2(parsed) => {
                assert_eq!(parsed.folders.len(), 1);
                assert_eq!(parsed.feed.len(), 2);
                assert!(parsed.feed.iter().any(|entry| entry.record.is_none()));
                assert_eq!(parsed.deleted_paths, export.deleted_paths);
                assert_eq!(parsed.min_fight_skips, export.min_fight_skips);
            }
            ImportPayload::Legacy(_) => panic!("v2 envelope parsed as legacy"),
        }
    }

    #[test]
    fn export_settings_have_folders_and_squad_plans_removed() {
        let mut settings = crate::config::AppConfig::default();
        settings.sessions.push(crate::config::SavedSession {
            id: "root".to_string(),
            name: "Root".to_string(),
            color: "#ffffff".to_string(),
            logs: Vec::new(),
            subfolders: None,
        });
        settings.squad_plans.push(Default::default());

        sanitize_export_settings(&mut settings);
        assert!(settings.sessions.is_empty());
        assert!(settings.squad_plans.is_empty());
    }

    #[test]
    fn legacy_full_config_still_parses() {
        let legacy = crate::config::AppConfig::default();
        let json = serde_json::to_string_pretty(&legacy).unwrap();
        match parse_settings_export(&json).unwrap() {
            ImportPayload::Legacy(settings) => {
                assert_eq!(settings.logs_directory, legacy.logs_directory);
            }
            ImportPayload::V2(_) => panic!("legacy config parsed as v2"),
        }
    }

    #[test]
    fn unsupported_v2_version_is_rejected() {
        let mut export = sample_export();
        export.version = 2;
        let json = serde_json::to_string_pretty(&export).unwrap();
        assert!(parse_settings_export(&json).is_err());
    }
}