//! Holding the Fn (🌐) key as the dictation shortcut.
//!
//! macOS's hotkey API can't register Fn on its own, so Voca watches modifier changes and key
//! presses with AppKit event monitors: a global one for other apps, and a local one for Voca's
//! own windows (the setup guide's practice box). Watching keys pressed in other apps needs the
//! Accessibility permission. The monitors only report what happened; `shortcut::on_fn_input`
//! and `shortcut::FnTracker` decide what it means.

use std::{
    ptr::NonNull,
    sync::atomic::{AtomicBool, Ordering},
};

use block2::RcBlock;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventType};
use tauri::AppHandle;

use crate::shortcut::{self, KeyInput};

static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Starts watching the keyboard, once for the app's lifetime (the monitors ignore Fn while
/// another shortcut is chosen). Can be called from any thread: AppKit work runs on the main one.
pub fn install(app: &AppHandle) -> Result<(), String> {
    if INSTALLED.load(Ordering::SeqCst) {
        return Ok(());
    }
    let handle = app.clone();
    app.run_on_main_thread(move || {
        if INSTALLED.swap(true, Ordering::SeqCst) {
            return;
        }
        let mask = NSEventMask::FlagsChanged | NSEventMask::KeyDown;

        let app = handle.clone();
        let global = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit passes a valid event for the duration of the call.
            let event = unsafe { event.as_ref() };
            if let Some(input) = input_of(event) {
                shortcut::on_fn_input(&app, input);
            }
        });
        let app = handle.clone();
        let local = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: as above.
            if let Some(input) = input_of(unsafe { event.as_ref() }) {
                shortcut::on_fn_input(&app, input);
            }
            // Hand the event on unchanged, so typing in Voca's windows keeps working.
            event.as_ptr()
        });

        let global_monitor = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &global);
        // SAFETY: the handler returns the event it was given, a valid pointer.
        let local_monitor =
            unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &local) };
        if global_monitor.is_none() || local_monitor.is_none() {
            log::warn!("macOS didn't let Voca watch the Fn key");
            INSTALLED.store(false, Ordering::SeqCst);
            return;
        }
        // The monitors stay for the app's lifetime, so their handles are never released.
        std::mem::forget(global_monitor);
        std::mem::forget(local_monitor);
        log::info!("Watching the Fn key");
    })
    .map_err(|err| format!("Couldn't start watching the Fn key: {err}"))
}

/// What an AppKit event means for the Fn shortcut.
fn input_of(event: &NSEvent) -> Option<KeyInput> {
    let kind = event.r#type();
    if kind == NSEventType::FlagsChanged {
        let flags = event.modifierFlags();
        let others = NSEventModifierFlags::Shift
            | NSEventModifierFlags::Control
            | NSEventModifierFlags::Option
            | NSEventModifierFlags::Command;
        Some(KeyInput::Modifiers {
            fn_down: flags.contains(NSEventModifierFlags::Function),
            others_down: flags.intersects(others),
        })
    } else if kind == NSEventType::KeyDown {
        Some(KeyInput::Key)
    } else {
        None
    }
}
