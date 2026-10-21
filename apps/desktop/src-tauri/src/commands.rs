//! Commands the web UI can call (`invoke(...)` in `src/api.ts`).
//!
//! They are `async` so Tauri runs them off the main thread; some of them (registering a
//! shortcut, changing the menu) wait for the main thread to do the work.

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::{
    app_state::{self, AppState, events},
    history::Entry,
    invite,
    permissions::{self, Permissions, PrivacyPane},
    settings::{Settings, SettingsPatch},
    shortcut,
    state::StateView,
    transcribe::{self, Account},
};

/// Everything the settings window shows, in one call.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    settings: Settings,
    status: StateView,
    permissions: Permissions,
    history: Vec<Entry>,
    has_access_token: bool,
    shortcut_error: Option<String>,
    platform: &'static str,
    version: String,
}

#[tauri::command]
pub async fn get_snapshot(app: AppHandle) -> Result<Snapshot, String> {
    let state = app.state::<AppState>();
    Ok(Snapshot {
        settings: state.settings.lock().unwrap().clone(),
        status: state.status.lock().unwrap().clone(),
        permissions: permissions::check(),
        history: state.history.lock().unwrap().entries().to_vec(),
        has_access_token: app_state::has_access_token(&app),
        shortcut_error: state.shortcut_error.lock().unwrap().clone(),
        platform: std::env::consts::OS,
        version: app.package_info().version.to_string(),
    })
}

/// Applies only the fields in `changes`; returns the full, saved settings.
#[tauri::command]
pub async fn update_settings(app: AppHandle, changes: SettingsPatch) -> Result<Settings, String> {
    app_state::update_settings(&app, changes)
}

/// Turns the dictation shortcut off while the settings window records a new one.
#[tauri::command]
pub async fn set_shortcut_suspended(app: AppHandle, suspended: bool) -> Result<(), String> {
    shortcut::set_suspended(&app, suspended)
}

#[tauri::command]
pub async fn get_permissions() -> Result<Permissions, String> {
    Ok(permissions::check())
}

/// Shows the macOS microphone prompt; the result arrives as a `voca://permissions` event.
#[tauri::command]
pub async fn request_microphone_access(app: AppHandle) -> Result<(), String> {
    permissions::request_microphone(move |granted| {
        log::info!(
            "Microphone access {}",
            if granted { "granted" } else { "denied" }
        );
        let _ = app.emit(events::PERMISSIONS, permissions::check());
    });
    Ok(())
}

/// Shows the macOS Accessibility prompt. Returns whether access is already granted.
#[tauri::command]
pub async fn request_accessibility_access() -> Result<bool, String> {
    Ok(permissions::prompt_accessibility())
}

#[tauri::command]
pub async fn open_privacy_settings(pane: PrivacyPane) -> Result<(), String> {
    permissions::open_privacy_settings(pane)
}

#[tauri::command]
pub async fn copy_history_entry(app: AppHandle, id: u64) -> Result<(), String> {
    app_state::copy_history_entry(&app, id)
}

#[tauri::command]
pub async fn clear_history(app: AppHandle) -> Result<(), String> {
    app_state::clear_history(&app);
    Ok(())
}

/// Saves the access token for the Voca server (an empty token removes it), or uses an invite
/// code (`voca://connect?…`), which also sets the server address. The token is never sent back
/// to the UI; this returns only whether one is set.
#[tauri::command]
pub async fn set_access_token(app: AppHandle, token: String) -> Result<bool, String> {
    if invite::is_invite(&token) {
        app_state::apply_invite(&app, &token)?;
        return Ok(true);
    }
    app_state::set_access_token(&app, &token)
}

/// Checks the server address and access token by asking the server who the token belongs to.
#[tauri::command]
pub async fn test_connection(app: AppHandle) -> Result<Account, String> {
    let server = app_state::server(&app);
    // The HTTP client blocks, so it must not run on an async worker thread.
    tauri::async_runtime::spawn_blocking(move || transcribe::check_connection(&server))
        .await
        .map_err(|err| format!("Connection check failed: {err}"))?
}

/// Opens the folder with Voca's log files, for troubleshooting.
#[tauri::command]
pub async fn open_logs_folder(app: AppHandle) -> Result<(), String> {
    let dir = app.path().app_log_dir().map_err(|err| err.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(&dir)
        .status()
        .map(|_| ())
        .map_err(|err| format!("Couldn't open {}: {err}", dir.display()))
}
