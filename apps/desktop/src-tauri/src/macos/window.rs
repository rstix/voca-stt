//! Shows the recording indicator without activating Voca, also over full-screen apps.
//!
//! A normal "show window" makes the window key, which would move keyboard focus away from the
//! app the user is dictating into, and ⌘V would then paste into Voca itself. Instead the
//! indicator is ordered to the front "regardless" of activation, and ignores the mouse. (It is
//! also created non-focusable, see `windows.rs`.)
//!
//! macOS only shows another app's window on a full-screen app's space if it is a non-activating
//! panel (`NSPanel`), joins all apps' spaces, and sits above full-screen content (the screen-saver
//! level). Tauri creates a plain window, so the indicator is turned into a panel the first time
//! it is shown.

use objc2::{ClassType, ffi, runtime::AnyObject};
use objc2_app_kit::{
    NSPanel, NSScreenSaverWindowLevel, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::NSObjectProtocol;
use tauri::WebviewWindow;

pub fn show_without_focus(window: &WebviewWindow) {
    let target = window.clone();
    let _ = window.run_on_main_thread(move || {
        let Ok(pointer) = target.ns_window() else {
            return;
        };
        // SAFETY: Tauri hands out a valid NSWindow pointer, used here on the main thread.
        let ns_window = unsafe { &*pointer.cast::<NSWindow>() };
        make_panel(ns_window);
        ns_window.setLevel(NSScreenSaverWindowLevel);
        ns_window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::CanJoinAllApplications
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        ns_window.setIgnoresMouseEvents(true);
        ns_window.setHasShadow(false);
        ns_window.orderFrontRegardless();
    });
}

/// Turns the indicator's window into a non-activating panel (once). Swapping the class of an
/// existing window is how Tauri apps usually get a panel; it is only done if a panel fits in the
/// memory of the window Tauri made. Otherwise the indicator stays a window, which works except
/// over full-screen apps.
fn make_panel(ns_window: &NSWindow) {
    if ns_window.isKindOfClass(NSPanel::class()) {
        return;
    }
    let object = (ns_window as *const NSWindow)
        .cast_mut()
        .cast::<AnyObject>();
    // SAFETY: plain runtime queries on valid classes.
    let fits = unsafe {
        ffi::class_getInstanceSize(NSPanel::class())
            <= ffi::class_getInstanceSize(ns_window.class())
    };
    if !fits {
        log::warn!("The recording indicator can't be shown over full-screen apps");
        return;
    }
    // SAFETY: NSPanel is a subclass of NSWindow that fits in the window's memory (checked
    // above). Tauri's window class only adds a focus flag, read by methods NSPanel replaces.
    unsafe { ffi::object_setClass(object, NSPanel::class()) };
    // SAFETY: the object is an NSPanel now.
    let panel = unsafe { &*(ns_window as *const NSWindow).cast::<NSPanel>() };
    panel.setStyleMask(panel.styleMask() | NSWindowStyleMask::NonactivatingPanel);
    panel.setFloatingPanel(true);
    panel.setBecomesKeyOnlyIfNeeded(true);
    // Panels hide when their app isn't active, and Voca never is.
    panel.setHidesOnDeactivate(false);
    log::info!("Recording indicator set up as a panel");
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
