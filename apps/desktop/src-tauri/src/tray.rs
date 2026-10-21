//! The menu-bar icon and its menu: status, retrying a failed dictation, meeting notes, language
//! switch, recent dictations, settings, quit.

use std::{sync::atomic::Ordering, time::Duration};

use tauri::{
    AppHandle, Manager, Wry,
    image::Image,
    include_image,
    menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
    tray::TrayIconBuilder,
};

use crate::{
    app_state::{self, AppState},
    history::Entry,
    meetings::{self, Meetings},
    settings::{Language, Settings},
    shortcut,
    state::{Event, Outcome, StateView},
    windows,
};

const TRAY_ID: &str = "voca";
/// Template image: macOS recolours it to match light and dark menu bars.
const IDLE_ICON: Image<'static> = include_image!("icons/tray-idle.png");
const RECORDING_ICON: Image<'static> = include_image!("icons/tray-recording.png");
const RECENT_IN_MENU: usize = 5;

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(IDLE_ICON)
        .icon_as_template(true)
        .tooltip("Voca")
        .menu(&build_menu(app)?)
        .show_menu_on_left_click(true)
        .on_menu_event(on_menu_event)
        .build(app)?;
    Ok(())
}

/// Rebuilds the icon and menu from the current state.
///
/// Runs on the main thread without making the caller wait, so state changes (and the microphone
/// starting right after a press) are never held up by rebuilding the menu.
pub fn refresh(app: &AppHandle) {
    let handle = app.clone();
    if let Err(err) = app.run_on_main_thread(move || rebuild(&handle)) {
        log::warn!("Couldn't schedule a menu update: {err}");
    }
}

/// Updates only the text next to the icon (the meeting clock), without rebuilding the menu.
pub fn refresh_title(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(tray) = handle.tray_by_id(TRAY_ID) {
            let _ = tray.set_title(current_title(&handle).as_deref());
        }
    });
}

fn current_title(app: &AppHandle) -> Option<String> {
    let settings = app.state::<AppState>().settings.lock().unwrap().clone();
    let meeting = app.state::<Meetings>().recording_since();
    menu_bar_title(&settings, meeting.map(|since| since.elapsed()))
}

fn rebuild(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let status = app.state::<AppState>().status.lock().unwrap().clone();
    let meeting = app.state::<Meetings>().recording_since().is_some();
    let recording = meeting || matches!(status, StateView::Recording { .. });
    let _ = tray.set_title(current_title(app).as_deref());
    let _ = tray.set_icon(Some(if recording { RECORDING_ICON } else { IDLE_ICON }));
    let _ = tray.set_icon_as_template(!recording);
    let _ = tray.set_tooltip(Some(if recording { "Voca: recording" } else { "Voca" }));
    match build_menu(app) {
        Ok(menu) => {
            let _ = tray.set_menu(Some(menu));
        }
        Err(err) => log::warn!("Couldn't rebuild the menu: {err}"),
    }
}

fn build_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    // Copy everything out first: the menu API waits for the main thread, so no locks are held.
    let state = app.state::<AppState>();
    let settings = state.settings.lock().unwrap().clone();
    let status = state.status.lock().unwrap().clone();
    let shortcut_error = state.shortcut_error.lock().unwrap().clone();
    let retry_available = state.retry_available.load(Ordering::Relaxed);
    let recent: Vec<Entry> = state
        .history
        .lock()
        .unwrap()
        .entries()
        .iter()
        .take(RECENT_IN_MENU)
        .cloned()
        .collect();

    let status_text = if shortcut_error.is_some() {
        "Shortcut unavailable, open Settings".to_string()
    } else {
        status_line(&status, &settings)
    };
    let status_item = MenuItem::with_id(app, "status", status_text, false, None::<&str>)?;
    let cancel_item = MenuItem::with_id(
        app,
        "cancel",
        "Cancel Recording",
        matches!(status, StateView::Recording { .. }),
        None::<&str>,
    )?;
    let busy = matches!(
        status,
        StateView::Recording { .. } | StateView::Finalizing { .. } | StateView::Inserting
    );
    let retry_item = MenuItem::with_id(
        app,
        "retry",
        "Retry Last Dictation",
        retry_available && !busy,
        None::<&str>,
    )?;

    let meetings = app.state::<Meetings>();
    let meeting_item = if meetings.recording_since().is_some() {
        MenuItem::with_id(
            app,
            "meeting:stop",
            "Stop Meeting Notes",
            true,
            None::<&str>,
        )?
    } else {
        MenuItem::with_id(
            app,
            "meeting:start",
            format!("Start Meeting Notes ({})", settings.language.name()),
            true,
            None::<&str>,
        )?
    };
    let notes_item = MenuItem::with_id(
        app,
        "meeting:open",
        if meetings.transcribing() {
            "Meeting Notes… (transcribing)"
        } else {
            "Meeting Notes…"
        },
        true,
        None::<&str>,
    )?;

    let language_items = Language::ALL
        .iter()
        .map(|&language| {
            CheckMenuItem::with_id(
                app,
                format!("language:{}", language.code()),
                language.name(),
                true,
                language == settings.language,
                None::<&str>,
            )
        })
        .collect::<tauri::Result<Vec<_>>>()?;
    let language_menu = Submenu::with_items(
        app,
        format!("Language: {}", settings.language.name()),
        true,
        &as_items(&language_items),
    )?;

    let recent_items = if recent.is_empty() {
        vec![MenuItem::with_id(
            app,
            "recent:none",
            "Nothing yet",
            false,
            None::<&str>,
        )?]
    } else {
        recent
            .iter()
            .map(|entry| {
                MenuItem::with_id(
                    app,
                    format!("recent:{}", entry.id),
                    menu_label(&entry.text),
                    true,
                    None::<&str>,
                )
            })
            .collect::<tauri::Result<Vec<_>>>()?
    };
    let recent_menu =
        Submenu::with_items(app, "Copy Recent Dictation", true, &as_items(&recent_items))?;

    let settings_item = MenuItem::with_id(app, "settings", "Settings…", true, Some("CmdOrCtrl+,"))?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit Voca", true, Some("CmdOrCtrl+Q"))?;

    Menu::with_items(
        app,
        &[
            &status_item,
            &cancel_item,
            &retry_item,
            &PredefinedMenuItem::separator(app)?,
            &meeting_item,
            &notes_item,
            &PredefinedMenuItem::separator(app)?,
            &language_menu,
            &recent_menu,
            &PredefinedMenuItem::separator(app)?,
            &settings_item,
            &quit_item,
        ],
    )
}

fn as_items<T: IsMenuItem<Wry>>(items: &[T]) -> Vec<&dyn IsMenuItem<Wry>> {
    items
        .iter()
        .map(|item| item as &dyn IsMenuItem<Wry>)
        .collect()
}

fn status_line(status: &StateView, settings: &Settings) -> String {
    match status {
        StateView::Idle => format!("Hold {} to dictate", shortcut::display(&settings.shortcut)),
        StateView::Recording { language } => format!("Recording ({})…", language.name()),
        StateView::Finalizing { .. } => "Transcribing…".to_string(),
        StateView::Inserting => "Pasting…".to_string(),
        StateView::Finished { outcome } => match outcome {
            Outcome::Pasted => "Pasted".to_string(),
            Outcome::Copied | Outcome::CopiedNeedsAccessibility => {
                "Copied to clipboard".to_string()
            }
            Outcome::NothingHeard => "Didn't catch anything".to_string(),
        },
        StateView::Error { .. } => "Something went wrong, see the indicator".to_string(),
    }
}

/// Text next to the icon: how long a meeting has been recording, and the language code (e.g.
/// "CS") once a language shortcut is set.
fn menu_bar_title(settings: &Settings, meeting: Option<Duration>) -> Option<String> {
    let clock = meeting.map(|elapsed| format!("● {}", meetings::timestamp(elapsed.as_secs_f64())));
    let language =
        (!settings.language_shortcut.is_empty()).then(|| settings.language.code().to_uppercase());
    match (clock, language) {
        (Some(clock), Some(language)) => Some(format!("{clock} {language}")),
        (clock, language) => clock.or(language),
    }
}

/// First line of a dictation, shortened for the menu.
fn menu_label(text: &str) -> String {
    const MAX_CHARS: usize = 48;
    let line = text.lines().next().unwrap_or_default().trim();
    if line.chars().count() > MAX_CHARS {
        format!(
            "{}…",
            line.chars().take(MAX_CHARS).collect::<String>().trim_end()
        )
    } else {
        line.to_string()
    }
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    let id = event.id.as_ref();
    let result = if id == "settings" {
        windows::show_settings(app);
        Ok(())
    } else if id == "quit" {
        app.exit(0);
        Ok(())
    } else if id == "cancel" {
        app.state::<AppState>()
            .controller
            .send(Event::CancelRequested);
        Ok(())
    } else if id == "meeting:start" {
        // Starting waits for the microphone, and stopping for the recording to be saved: both
        // run off the main thread (this handler's thread).
        let app = app.clone();
        std::thread::spawn(move || {
            if meetings::start(&app).is_err() {
                // The Meetings page says what went wrong.
                windows::show_meetings(&app);
            }
        });
        Ok(())
    } else if id == "meeting:stop" {
        let app = app.clone();
        std::thread::spawn(move || meetings::stop(&app, None, None));
        Ok(())
    } else if id == "meeting:open" {
        windows::show_meetings(app);
        Ok(())
    } else if id == "retry" {
        // Pastes into whichever app has focus; choosing a menu-bar item doesn't change it.
        app.state::<AppState>()
            .controller
            .send(Event::RetryRequested);
        Ok(())
    } else if let Some(code) = id.strip_prefix("language:") {
        if let Some(language) = Language::ALL
            .into_iter()
            .find(|language| language.code() == code)
        {
            // Settings changes must not run on the main thread (this handler's thread).
            let app = app.clone();
            std::thread::spawn(move || {
                if let Err(err) = app_state::set_language(&app, language) {
                    log::warn!("Couldn't switch language: {err}");
                }
            });
        }
        Ok(())
    } else if let Some(entry_id) = id.strip_prefix("recent:").and_then(|id| id.parse().ok()) {
        app_state::copy_history_entry(app, entry_id)
    } else {
        Ok(())
    };
    if let Err(err) = result {
        log::warn!("Menu action {id} failed: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_labels_are_short_single_lines() {
        assert_eq!(menu_label("Hello\nworld"), "Hello");
        let long = "a".repeat(100);
        assert_eq!(menu_label(&long).chars().count(), 49);
        assert!(menu_label(&long).ends_with('…'));
    }

    #[test]
    fn the_menu_bar_shows_the_language_once_it_can_be_switched() {
        assert_eq!(menu_bar_title(&Settings::default(), None), None);
        let switchable = Settings {
            language: Language::Cs,
            language_shortcut: "Control+Alt+KeyL".into(),
            ..Settings::default()
        };
        assert_eq!(menu_bar_title(&switchable, None).as_deref(), Some("CS"));
    }

    #[test]
    fn the_menu_bar_shows_how_long_a_meeting_has_been_recording() {
        let minutes = Some(Duration::from_secs(12 * 60 + 34));
        assert_eq!(
            menu_bar_title(&Settings::default(), minutes).as_deref(),
            Some("● 12:34")
        );
        let switchable = Settings {
            language_shortcut: "Control+Alt+KeyL".into(),
            ..Settings::default()
        };
        assert_eq!(
            menu_bar_title(&switchable, minutes).as_deref(),
            Some("● 12:34 EN")
        );
    }

    #[test]
    fn idle_status_names_the_shortcut() {
        assert_eq!(
            status_line(&StateView::Idle, &Settings::default()),
            "Hold ⌃⌥Space to dictate"
        );
    }
}
