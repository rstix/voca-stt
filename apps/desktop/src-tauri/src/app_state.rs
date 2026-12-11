//! State shared across the app (settings, recent dictations, current status) and the operations
//! that change it. Every change is saved, sent to the UI as an event, and reflected in the menu.
//!
//! Locks are only held briefly to copy data in or out, never while calling Tauri APIs that wait
//! for the main thread, so menu clicks and shortcut events can't deadlock against the controller.
//! The one exception is `settings_update`, which serializes whole settings changes (including
//! registering a new shortcut); the main thread never takes it.

use std::{
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::{
    controller::Controller,
    history::{Entry, History},
    insert::{self, InsertOptions},
    invite,
    settings::{Language, Settings, SettingsPatch},
    shortcut::{self, ActiveShortcut},
    state::{Event, StateView},
    storage, transcribe, tray,
};

/// Events sent to the web UI.
pub mod events {
    pub const STATE: &str = "voca://state";
    pub const SETTINGS: &str = "voca://settings";
    pub const HISTORY: &str = "voca://history";
    pub const PERMISSIONS: &str = "voca://permissions";
    /// Microphone input level (RMS, 0.0–1.0), sent to the indicator ~20× a second while recording.
    pub const LEVEL: &str = "voca://level";
}

pub struct Paths {
    pub settings: PathBuf,
    pub history: PathBuf,
    /// The access token for the Voca server (owner-only file, never sent to the UI).
    pub credentials: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credentials {
    pub access_token: Option<String>,
}

pub struct AppState {
    pub settings: Mutex<Settings>,
    /// Held for a whole settings change, so concurrent changes apply one after another.
    settings_update: Mutex<()>,
    pub history: Mutex<History>,
    pub status: Mutex<StateView>,
    /// A failed recording is kept that "Retry Last Dictation" would send again.
    pub retry_available: AtomicBool,
    access_token: Mutex<Option<String>>,
    pub shortcut: ActiveShortcut,
    /// Why the configured shortcut couldn't be registered, if it couldn't.
    pub shortcut_error: Mutex<Option<String>>,
    pub controller: Controller,
    pub paths: Paths,
}

impl AppState {
    pub fn new(
        settings: Settings,
        history: History,
        access_token: Option<String>,
        controller: Controller,
        paths: Paths,
    ) -> Self {
        AppState {
            access_token: Mutex::new(access_token),
            settings: Mutex::new(settings),
            settings_update: Mutex::new(()),
            history: Mutex::new(history),
            status: Mutex::new(StateView::Idle),
            retry_available: AtomicBool::new(false),
            shortcut: ActiveShortcut::default(),
            shortcut_error: Mutex::new(None),
            controller,
            paths,
        }
    }
}

/// Applies a settings change from the UI or the menu: validates it, switches the shortcut if it
/// changed, saves, and updates every window and the menu.
///
/// Don't call this on the main thread: registering a new shortcut waits for the main thread.
pub fn update_settings(app: &AppHandle, patch: SettingsPatch) -> Result<Settings, String> {
    let state = app.state::<AppState>();
    let _one_at_a_time = state.settings_update.lock().unwrap();
    patch.validate()?;
    let shortcut_requested = patch.shortcut.is_some();
    let old = state.settings.lock().unwrap().clone();
    let new = patch.apply_to(&old);
    new.check()?;

    let shortcut_broken = state.shortcut_error.lock().unwrap().is_some();
    if new.shortcut != old.shortcut || (shortcut_broken && shortcut_requested) {
        shortcut::activate(app, &new.shortcut)?;
        *state.shortcut_error.lock().unwrap() = None;
    } else if shortcut_broken {
        // Retry the shortcut that failed earlier, but don't let it block an unrelated change
        // (say, the server address while another app holds the shortcut).
        match shortcut::activate(app, &new.shortcut) {
            Ok(()) => *state.shortcut_error.lock().unwrap() = None,
            Err(err) => log::warn!("Shortcut still unavailable: {err}"),
        }
    }
    if new.language_shortcut != old.language_shortcut {
        shortcut::activate_language(app, &new.language_shortcut)?;
    }
    // Store the new settings before clearing history, so a dictation finishing right now
    // already sees "keep history" off (see `remember`).
    *state.settings.lock().unwrap() = new.clone();
    if new.language != old.language {
        // A dictation being recorded right now switches too.
        state.controller.send(Event::LanguageChanged {
            language: new.language,
        });
    }
    if old.keep_history && !new.keep_history {
        clear_history(app);
    }
    let saved = storage::write_json(&state.paths.settings, &new);

    let _ = app.emit(events::SETTINGS, &new);
    tray::refresh(app);
    saved.map(|()| new)
}

pub fn set_language(app: &AppHandle, language: Language) -> Result<(), String> {
    let patch = SettingsPatch {
        language: Some(language),
        ..SettingsPatch::default()
    };
    update_settings(app, patch).map(|_| ())
}

/// Switches to the other language of the pair (the language shortcut).
///
/// Don't call this on the main thread (see `update_settings`).
pub fn switch_language(app: &AppHandle) -> Result<Language, String> {
    let state = app.state::<AppState>();
    let next = {
        let settings = state.settings.lock().unwrap();
        settings.language.switched(settings.language_pair)
    };
    set_language(app, next)?;
    log::info!("Language switched to {}", next.code());
    Ok(next)
}

pub fn language(app: &AppHandle) -> Language {
    app.state::<AppState>().settings.lock().unwrap().language
}

/// Whether to mute the Mac's sound while dictating.
pub fn mute_while_dictating(app: &AppHandle) -> bool {
    app.state::<AppState>()
        .settings
        .lock()
        .unwrap()
        .mute_while_dictating
}

/// Whether meeting recordings are kept after they are transcribed.
pub fn keep_meeting_audio(app: &AppHandle) -> bool {
    app.state::<AppState>()
        .settings
        .lock()
        .unwrap()
        .keep_meeting_audio
}

/// The microphone chosen in Settings (a device id), or empty for the Mac's default input.
pub fn microphone(app: &AppHandle) -> String {
    app.state::<AppState>()
        .settings
        .lock()
        .unwrap()
        .microphone
        .clone()
}

/// Where to send recordings: the configured server and the stored access token.
pub fn server(app: &AppHandle) -> transcribe::Server {
    let state = app.state::<AppState>();
    let url = state.settings.lock().unwrap().server_url.clone();
    let token = state.access_token.lock().unwrap().clone();
    transcribe::Server { url, token }
}

pub fn has_access_token(app: &AppHandle) -> bool {
    app.state::<AppState>()
        .access_token
        .lock()
        .unwrap()
        .is_some()
}

/// Checks a pasted token. `None` means empty (remove the token).
pub fn validated_access_token(token: &str) -> Result<Option<String>, String> {
    let token = token.trim();
    if token.chars().any(char::is_whitespace) || token.len() > 200 {
        return Err("That doesn't look like an access token. Paste it again.".to_string());
    }
    Ok((!token.is_empty()).then(|| token.to_string()))
}

/// Uses an invite code: saves its token, then its server address.
///
/// Both are checked before anything is saved. The token is saved first: if saving the address
/// then failed, the new token would go to the old server, never the old token to the new one.
pub fn apply_invite(app: &AppHandle, code: &str) -> Result<(), String> {
    let invite = invite::parse(code)?;
    let patch = SettingsPatch {
        server_url: Some(invite.server_url),
        ..SettingsPatch::default()
    };
    patch.validate()?;
    set_access_token(app, &invite.token)?;
    update_settings(app, patch)?;
    log::info!("Invite code used");
    Ok(())
}

/// Saves (or, if empty, removes) the access token. Returns whether one is now set.
pub fn set_access_token(app: &AppHandle, token: &str) -> Result<bool, String> {
    let token = validated_access_token(token)?;
    let state = app.state::<AppState>();
    // Held while writing, so two quick saves can't leave the file and memory disagreeing.
    let mut current = state.access_token.lock().unwrap();
    let credentials = Credentials {
        access_token: token.clone(),
    };
    storage::write_private_json(&state.paths.credentials, &credentials)?;
    let has_token = token.is_some();
    *current = token;
    drop(current);
    log::info!(
        "Access token {}",
        if has_token { "saved" } else { "removed" }
    );
    Ok(has_token)
}

pub fn insert_options(app: &AppHandle) -> InsertOptions {
    let settings = app.state::<AppState>().settings.lock().unwrap().clone();
    InsertOptions {
        auto_paste: settings.auto_paste,
        restore_clipboard: settings.restore_clipboard,
    }
}

/// Records a new status from the controller and shows it in the UI and the menu.
pub fn set_status(app: &AppHandle, status: StateView) {
    *app.state::<AppState>().status.lock().unwrap() = status.clone();
    let _ = app.emit(events::STATE, &status);
    tray::refresh(app);
}

/// Records whether the last recording can be retried, and updates the menu.
pub fn set_retry_available(app: &AppHandle, available: bool) {
    app.state::<AppState>()
        .retry_available
        .store(available, Ordering::Relaxed);
    tray::refresh(app);
}

/// Saves a finished dictation to Recent. Returns `false` if the user doesn't keep history.
///
/// The setting is checked, and the file written, while holding the history lock. Clearing takes
/// the same lock, so a dictation finishing while history is being turned off can't write its
/// text back to disk afterwards, and two writes never overlap.
pub fn remember(app: &AppHandle, text: String, language: Language) -> bool {
    let state = app.state::<AppState>();
    let created_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64);
    let entries = {
        let mut history = state.history.lock().unwrap();
        if !state.settings.lock().unwrap().keep_history {
            return false;
        }
        history.add(text, language, created_at_ms);
        let entries = history.entries().to_vec();
        write_history_file(&state, &entries);
        entries
    };
    announce_history(app, &entries);
    true
}

pub fn clear_history(app: &AppHandle) {
    let state = app.state::<AppState>();
    {
        let mut history = state.history.lock().unwrap();
        history.clear();
        write_history_file(&state, &[]);
    }
    announce_history(app, &[]);
}

pub fn copy_history_entry(app: &AppHandle, id: u64) -> Result<(), String> {
    let state = app.state::<AppState>();
    let text = state
        .history
        .lock()
        .unwrap()
        .get(id)
        .map(|entry| entry.text.clone());
    let text = text.ok_or("That dictation is no longer in Recent")?;
    insert::copy_text(&text)
}

/// Call while holding the history lock.
fn write_history_file(state: &AppState, entries: &[Entry]) {
    if let Err(err) = storage::write_json(&state.paths.history, &entries) {
        log::warn!("Couldn't save recent dictations: {err}");
    }
}

fn announce_history(app: &AppHandle, entries: &[Entry]) {
    let _ = app.emit(events::HISTORY, entries);
    tray::refresh(app);
}
