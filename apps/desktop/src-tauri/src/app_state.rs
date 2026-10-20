//! State shared across the app (settings, recent dictations, current status) and the operations
//! that change it. Every change is saved, sent to the UI as an event, and reflected in the menu.
//!
//! Locks are only held briefly to copy data in or out, never while calling Tauri APIs that wait
//! for the main thread, so menu clicks and shortcut events can't deadlock against the controller.

use std::{
    path::PathBuf,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use tauri::{AppHandle, Emitter, Manager};

use crate::{
    controller::Controller,
    history::{Entry, History},
    insert::{self, InsertOptions},
    settings::{Language, Settings},
    shortcut::{self, ActiveShortcut},
    state::StateView,
    storage, tray,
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
}

pub struct AppState {
    pub settings: Mutex<Settings>,
    pub history: Mutex<History>,
    pub status: Mutex<StateView>,
    pub shortcut: ActiveShortcut,
    /// Why the configured shortcut couldn't be registered, if it couldn't.
    pub shortcut_error: Mutex<Option<String>>,
    pub controller: Controller,
    pub paths: Paths,
}

impl AppState {
    pub fn new(settings: Settings, history: History, controller: Controller, paths: Paths) -> Self {
        AppState {
            settings: Mutex::new(settings),
            history: Mutex::new(history),
            status: Mutex::new(StateView::Idle),
            shortcut: ActiveShortcut::default(),
            shortcut_error: Mutex::new(None),
            controller,
            paths,
        }
    }
}

/// Applies new settings from the UI or the menu: validates them, switches the shortcut if it
/// changed, saves, and updates every window and the menu.
pub fn update_settings(app: &AppHandle, new: Settings) -> Result<Settings, String> {
    new.validate()?;
    let state = app.state::<AppState>();
    let old = state.settings.lock().unwrap().clone();
    let shortcut_broken = state.shortcut_error.lock().unwrap().is_some();

    if new.shortcut != old.shortcut || shortcut_broken {
        shortcut::activate(app, &new.shortcut)?;
        *state.shortcut_error.lock().unwrap() = None;
    }
    if old.keep_history && !new.keep_history {
        clear_history(app)?;
    }
    *state.settings.lock().unwrap() = new.clone();
    storage::write_json(&state.paths.settings, &new)?;

    let _ = app.emit(events::SETTINGS, &new);
    tray::refresh(app);
    Ok(new)
}

pub fn set_language(app: &AppHandle, language: Language) -> Result<(), String> {
    let mut settings = app.state::<AppState>().settings.lock().unwrap().clone();
    settings.language = language;
    update_settings(app, settings).map(|_| ())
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

/// Saves a finished dictation to Recent (if the user keeps history).
pub fn remember(app: &AppHandle, text: String, language: Language) {
    let state = app.state::<AppState>();
    if !state.settings.lock().unwrap().keep_history {
        return;
    }
    let created_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64);
    let entries = {
        let mut history = state.history.lock().unwrap();
        history.add(text, language, created_at_ms);
        history.entries().to_vec()
    };
    save_history(app, entries);
}

pub fn clear_history(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    state.history.lock().unwrap().clear();
    save_history(app, Vec::new());
    Ok(())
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

fn save_history(app: &AppHandle, entries: Vec<Entry>) {
    let state = app.state::<AppState>();
    if let Err(err) = storage::write_json(&state.paths.history, &entries) {
        log::warn!("Couldn't save recent dictations: {err}");
    }
    let _ = app.emit(events::HISTORY, &entries);
    tray::refresh(app);
}
