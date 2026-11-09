//! Voca's two windows: Settings (a normal window opened from the menu bar) and the recording
//! indicator (a small pill near the bottom of the screen that never takes focus).

use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    Window, WindowEvent,
};

pub const SETTINGS: &str = "settings";
pub const OVERLAY: &str = "overlay";
/// Tells the settings window which page to show.
const NAVIGATE: &str = "voca://navigate";

/// Indicator size and distance from the bottom of the usable screen area, in points.
const OVERLAY_WIDTH: f64 = 340.0;
const OVERLAY_HEIGHT: f64 = 64.0;
const OVERLAY_BOTTOM_MARGIN: f64 = 72.0;

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    // Both windows load the same React app, which picks a view based on the window label.
    WebviewWindowBuilder::new(app, SETTINGS, WebviewUrl::App("index.html".into()))
        .title("Voca")
        .inner_size(560.0, 720.0)
        .min_inner_size(480.0, 520.0)
        .visible(false)
        .center()
        .build()?;

    WebviewWindowBuilder::new(app, OVERLAY, WebviewUrl::App("index.html".into()))
        .title("Voca recording indicator")
        .inner_size(OVERLAY_WIDTH, OVERLAY_HEIGHT)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .focused(false)
        // Never change this later: on macOS the window becomes a panel when first shown
        // (`macos/window.rs`), and Tauri can't change a panel's focusability.
        .focusable(false)
        .visible(false)
        .build()?;
    Ok(())
}

pub fn show_settings(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(SETTINGS) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Opens the settings window on the Meetings page.
pub fn show_meetings(app: &AppHandle) {
    show_settings(app);
    let _ = app.emit_to(SETTINGS, NAVIGATE, "meetings");
}

/// Closing Settings only hides it, so the app keeps running in the menu bar.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if window.label() != SETTINGS {
        return;
    }
    if let WindowEvent::CloseRequested { api, .. } = event {
        api.prevent_close();
        let _ = window.hide();
        // In case the window was closed while recording a new shortcut.
        if let Err(err) = crate::shortcut::set_suspended(window.app_handle(), false) {
            log::warn!("Couldn't re-enable the shortcut: {err}");
        }
    }
}

/// Shows the indicator. The work is queued on the main thread and this returns immediately, so
/// the controller never waits on window management.
pub fn show_overlay(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(window) = handle.get_webview_window(OVERLAY) else {
            return;
        };
        place_overlay(&handle, &window);
        #[cfg(target_os = "macos")]
        crate::macos::window::show_without_focus(&window);
        #[cfg(not(target_os = "macos"))]
        let _ = window.show();
    });
}

pub fn hide_overlay(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(window) = handle.get_webview_window(OVERLAY) else {
            return;
        };
        #[cfg(target_os = "macos")]
        crate::macos::window::hide(&window);
        #[cfg(not(target_os = "macos"))]
        let _ = window.hide();
    });
}

/// Bottom centre of the screen the mouse pointer is on, just above the Dock.
fn place_overlay(app: &AppHandle, window: &WebviewWindow) {
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|cursor| app.monitor_from_point(cursor.x, cursor.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return;
    };
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let width = OVERLAY_WIDTH * scale;
    let height = OVERLAY_HEIGHT * scale;
    let x = f64::from(area.position.x) + (f64::from(area.size.width) - width) / 2.0;
    let y = f64::from(area.position.y) + f64::from(area.size.height)
        - height
        - OVERLAY_BOTTOM_MARGIN * scale;
    let _ = window.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
}
