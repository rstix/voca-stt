//! Shows the recording indicator without activating Voca.
//!
//! A normal "show window" makes the window key, which would move keyboard focus away from the
//! app the user is dictating into, and ⌘V would then paste into Voca itself. Instead the
//! indicator is ordered to the front "regardless" of activation, floats above full-screen
//! apps, and ignores the mouse. (It is also created non-focusable, see `windows.rs`.)

use objc2_app_kit::{NSStatusWindowLevel, NSWindow, NSWindowCollectionBehavior};
use tauri::WebviewWindow;

pub fn show_without_focus(window: &WebviewWindow) {
    let target = window.clone();
    let _ = window.run_on_main_thread(move || {
        let Ok(pointer) = target.ns_window() else {
            return;
        };
        // SAFETY: Tauri hands out a valid NSWindow pointer, used here on the main thread.
        let ns_window = unsafe { &*pointer.cast::<NSWindow>() };
        ns_window.setLevel(NSStatusWindowLevel);
        ns_window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        ns_window.setIgnoresMouseEvents(true);
        ns_window.setHasShadow(false);
        ns_window.orderFrontRegardless();
    });
}

pub fn hide(window: &WebviewWindow) {
    let target = window.clone();
    let _ = window.run_on_main_thread(move || {
        if let Ok(pointer) = target.ns_window() {
            // SAFETY: as above.
            let ns_window = unsafe { &*pointer.cast::<NSWindow>() };
            ns_window.orderOut(None);
        }
    });
}
