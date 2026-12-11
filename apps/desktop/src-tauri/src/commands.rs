//! Commands the web UI can call (`invoke(...)` in `src/api.ts`).
//!
//! They are `async` so Tauri runs them off the main thread; some of them (registering a
//! shortcut, changing the menu) wait for the main thread to do the work.

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::{
    app_state::{self, AppState, events},
    audio,
    history::Entry,
    invite,
    meetings::{self, Detail, MeetingId, MeetingList},
    permissions::{self, Permissions, PrivacyPane},
    settings::{Settings, SettingsPatch},
    shortcut,
    state::StateView,
    transcribe::{self, Account},
    windows,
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

/// The meetings, newest first, and why the last one couldn't start (if it couldn't).
#[tauri::command]
pub async fn list_meetings(app: AppHandle) -> Result<MeetingList, String> {
    blocking(move || Ok(meetings::list(&app))).await
}

/// The recording indicator's page shows a state (see `windows::overlay_rendered`).
#[tauri::command]
pub fn overlay_rendered() {
    windows::overlay_rendered();
}

/// The microphones connected now, for choosing one in Settings.
#[tauri::command]
pub async fn list_microphones() -> Result<Vec<audio::Microphone>, String> {
    blocking(|| Ok(audio::microphones())).await
}

/// Starts recording a meeting. Answers once the microphone is on.
#[tauri::command]
pub async fn start_meeting(app: AppHandle) -> Result<(), String> {
    blocking(move || meetings::start(&app).map(|_| ())).await
}

/// Pauses the meeting being recorded (the microphone goes off until it's resumed).
#[tauri::command]
pub async fn pause_meeting(app: AppHandle) -> Result<(), String> {
    blocking(move || meetings::pause(&app)).await
}

/// Resumes a paused meeting. Answers once the microphone is on again.
#[tauri::command]
pub async fn resume_meeting(app: AppHandle) -> Result<(), String> {
    blocking(move || meetings::resume(&app)).await
}

/// Stops the meeting being recorded. It waits to be transcribed (or deleted).
#[tauri::command]
pub async fn stop_meeting(app: AppHandle) -> Result<(), String> {
    blocking(move || {
        meetings::stop(&app, None, None);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn get_meeting(app: AppHandle, id: MeetingId) -> Result<Detail, String> {
    blocking(move || meetings::detail(&app, id)).await
}

/// Sends a recorded meeting to be transcribed (also again, after a failure).
#[tauri::command]
pub async fn transcribe_meeting(app: AppHandle, id: MeetingId) -> Result<(), String> {
    blocking(move || meetings::transcribe(&app, id)).await
}

#[tauri::command]
pub async fn delete_meeting(app: AppHandle, id: MeetingId) -> Result<(), String> {
    blocking(move || meetings::delete(&app, id)).await
}

/// Names a speaker in a meeting (empty: back to "Speaker N"). Returns the updated meeting.
#[tauri::command]
pub async fn rename_speaker(
    app: AppHandle,
    id: MeetingId,
    speaker: String,
    name: String,
) -> Result<Detail, String> {
    blocking(move || meetings::rename_speaker(&app, id, &speaker, &name)).await
}

/// Saves a meeting's recording to Downloads as a sound file. Returns where it went.
#[tauri::command]
pub async fn save_meeting_recording(app: AppHandle, id: MeetingId) -> Result<String, String> {
    blocking(move || meetings::save_recording(&app, id)).await
}

/// Copies a meeting's transcript, with names and times, to the clipboard.
#[tauri::command]
pub async fn copy_meeting(app: AppHandle, id: MeetingId) -> Result<(), String> {
    blocking(move || meetings::copy(&app, id)).await
}

/// Runs work that waits (on files, the microphone, the network) off the async runtime.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|err| format!("Something went wrong inside Voca ({err}). Try again."))?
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
