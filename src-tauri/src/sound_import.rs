// Custom upload-sound storage. Files are copied into the app config directory
// under sounds/ and referenced by a generated filename, so the original file
// can move or be deleted without breaking the app's setting.
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager};

const MAX_CUSTOM_SOUND_BYTES: u64 = 5 * 1024 * 1024;
const ALLOWED_EXTENSIONS: &[&str] = &["mp3", "wav"];

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomSoundInfo {
    pub file_name: String,
    pub size_bytes: u64,
}

fn custom_sound_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("Could not find the app config folder: {e}"))?
        .join("sounds");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create the sounds folder: {e}"))?;
    Ok(dir)
}

fn validate_file_name(file_name: &str) -> Result<String, String> {
    let name = file_name.trim();
    if name.is_empty() || name.len() > 120 {
        return Err("That custom sound name is not valid.".to_string());
    }
    if name.contains('/') || name.contains('\\') {
        return Err("Custom sound names must not contain path separators.".to_string());
    }
    if name != Path::new(name).file_name().and_then(|n| n.to_str()).unwrap_or("") {
        return Err("Custom sound names must not contain path separators.".to_string());
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    if !ALLOWED_EXTENSIONS.contains(&ext.as_str()) {
        return Err("Custom sounds must be .mp3 or .wav files.".to_string());
    }
    Ok(name.to_string())
}

fn generated_file_name(dir: &Path, ext: &str) -> Result<String, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..20 {
        let name = format!("custom-{stamp}-{attempt}.{ext}");
        if !dir.join(&name).exists() {
            return Ok(name);
        }
    }
    Err("Could not create a unique custom-sound filename.".to_string())
}

fn import_custom_sound_sync(
    app: &AppHandle,
    source: &Path,
) -> Result<CustomSoundInfo, String> {
    let metadata = std::fs::metadata(source)
        .map_err(|e| format!("Could not read the selected file: {e}"))?;
    if !metadata.is_file() {
        return Err("Please choose an audio file.".to_string());
    }
    if metadata.len() > MAX_CUSTOM_SOUND_BYTES {
        return Err("Custom sounds must be 5 MB or smaller.".to_string());
    }

    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .ok_or_else(|| "Custom sounds must be .mp3 or .wav files.".to_string())?;
    if !ALLOWED_EXTENSIONS.contains(&ext.as_str()) {
        return Err("Custom sounds must be .mp3 or .wav files.".to_string());
    }

    let dir = custom_sound_dir(app)?;
    let file_name = generated_file_name(&dir, &ext)?;
    let destination = dir.join(&file_name);
    std::fs::copy(source, &destination)
        .map_err(|e| format!("Could not copy the custom sound: {e}"))?;

    Ok(CustomSoundInfo {
        file_name,
        size_bytes: metadata.len(),
    })
}

#[tauri::command]
pub async fn pick_custom_sound(app: AppHandle) -> Result<CustomSoundInfo, String> {
    let picked = rfd::AsyncFileDialog::new()
        .set_title("Choose a custom upload sound")
        .add_filter("Audio files", &["mp3", "wav"])
        .pick_file()
        .await
        .ok_or_else(|| "No file selected.".to_string())?;

    let source = picked.path().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || import_custom_sound_sync(&app, &source))
        .await
        .map_err(|e| format!("Custom sound import failed: {e}"))?
}

#[tauri::command]
pub fn read_custom_sound(app: AppHandle, file_name: String) -> Result<Vec<u8>, String> {
    let file_name = validate_file_name(&file_name)?;
    let path = custom_sound_dir(&app)?.join(file_name);
    std::fs::read(&path).map_err(|e| format!("Could not read the custom sound: {e}"))
}

#[tauri::command]
pub fn delete_custom_sound(app: AppHandle, file_name: String) -> Result<(), String> {
    let file_name = validate_file_name(&file_name)?;
    let path = custom_sound_dir(&app)?.join(file_name);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Could not delete the custom sound: {e}")),
    }
}