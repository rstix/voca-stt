//! Voca: hold a shortcut, speak, release, and the text appears where your cursor is.
//!
//! How the pieces fit:
//! - `shortcut` turns key presses/releases into events for the `controller`.
//! - `controller` runs the `state` machine and carries out its effects using `audio`
//!   (microphone), `transcribe` (speech to text) and `insert` (paste into the focused app).
//! - `app_state` holds settings and recent dictations and keeps the UI (`windows`, `tray`) in sync.
//! - `meetings` records whole meetings to disk and has them transcribed with who said what.
//! - `commands` are what the React UI calls.
//! - `macos` contains all macOS-specific code.

mod app_state;
mod audio;
mod commands;
mod controller;
mod history;
mod insert;
mod invite;
#[cfg(target_os = "macos")]
mod macos;
mod meetings;
mod output;
mod permissions;
mod settings;
mod shortcut;
mod state;
mod storage;
mod transcribe;
mod tray;
mod wav;
mod windows;

use tauri::Manager;

use crate::{
    app_state::{AppState, Credentials, Paths},
    controller::Controller,
    history::History,
    meetings::Meetings,
    settings::Settings,
};

pub fn run() {
    log_crashes();
    tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                // Enough for a few weeks of dictation (the default, 40 kB, kept only a day or two).
                .max_file_size(1_000_000)
                .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepSome(3))
                .build(),
        )
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(shortcut::on_event)
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::update_settings,
            commands::set_shortcut_suspended,
            commands::get_permissions,
            commands::request_microphone_access,
            commands::request_accessibility_access,
            commands::open_privacy_settings,
            commands::copy_history_entry,
            commands::clear_history,
            commands::open_logs_folder,
            commands::set_access_token,
            commands::test_connection,
            commands::list_meetings,
            commands::list_microphones,
            commands::overlay_rendered,
            commands::start_meeting,
            commands::pause_meeting,
            commands::resume_meeting,
            commands::stop_meeting,
            commands::get_meeting,
            commands::transcribe_meeting,
            commands::delete_meeting,
            commands::rename_speaker,
            commands::copy_meeting,
            commands::save_meeting_recording,
        ])
        .setup(|app| {
            setup(app)?;
            Ok(())
        })
        .on_window_event(windows::on_window_event)
        .build(tauri::generate_context!())
        .expect("error while building Voca")
        .run(|app, event| match event {
            // Voca lives in the menu bar: closing its last window must not quit it.
            tauri::RunEvent::ExitRequested {
                code: None, api, ..
            } => api.prevent_exit(),
            // Quitting: keep a meeting that is being recorded, and turn the sound back on.
            tauri::RunEvent::Exit => {
                meetings::shut_down(app);
                output::unmute_others();
            }
            _ => {}
        });
}

/// Writes crashes (panics) to the log file as well, with the thread and the place in the code.
/// The crash message itself is only logged when it is fixed text, since others could contain
/// anything.
fn log_crashes() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let place = info
            .location()
            .map_or_else(|| "an unknown place".to_string(), ToString::to_string);
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .unwrap_or("message not logged");
        log::error!(
            "Crash in thread {} at {place}: {message}",
            thread.name().unwrap_or("unnamed")
        );
        default_hook(info);
    }));
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // Menu-bar app: no Dock icon. (The bundled app also sets LSUIElement in Info.plist.)
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    // So that problems after waking up can be matched with the log.
    #[cfg(target_os = "macos")]
    macos::power::log_sleep_and_wake();

    let config_dir = app.path().app_config_dir()?;
    let paths = Paths {
        settings: config_dir.join("settings.json"),
        history: config_dir.join("history.json"),
        credentials: config_dir.join("credentials.json"),
    };
    let settings: Settings = storage::read_json(&paths.settings).unwrap_or_default();
    let history = if settings.keep_history {
        History::from_entries(storage::read_json(&paths.history).unwrap_or_default())
    } else {
        History::default()
    };

    let handle = app.handle().clone();
    let controller = Controller::spawn(handle.clone());
    let credentials: Credentials = storage::read_json(&paths.credentials).unwrap_or_default();
    app.manage(AppState::new(
        settings.clone(),
        history,
        credentials.access_token,
        controller,
        paths,
    ));

    // Before the menu, which shows whether a meeting is recording.
    app.manage(Meetings::new(app.path().app_data_dir()?.join("meetings")));

    windows::create(&handle)?;
    tray::create(&handle)?;

    let shortcut_ok = match shortcut::activate(&handle, &settings.shortcut) {
        Ok(()) => true,
        Err(err) => {
            log::error!("{err}");
            *app.state::<AppState>().shortcut_error.lock().unwrap() = Some(err);
            tray::refresh(&handle);
            false
        }
    };

    if !settings.language_shortcut.is_empty()
        && let Err(err) = shortcut::activate_language(&handle, &settings.language_shortcut)
    {
        log::warn!("{err}");
    }

    // Open the window when there is something to set up. Until the setup guide is finished,
    // the window shows the guide.
    let needs_token = !app_state::has_access_token(&handle);
    if !settings.setup_complete
        || !shortcut_ok
        || needs_token
        || !permissions::check().all_granted()
    {
        windows::show_settings(&handle);
    }
    log::info!("Voca {} started", app.package_info().version);
    Ok(())
}
