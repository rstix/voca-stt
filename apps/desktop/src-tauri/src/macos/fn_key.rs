//! Holding the Fn (🌐) key as the dictation shortcut.
//!
//! macOS's hotkey API can't register Fn on its own, so Voca watches modifier changes and key
//! presses with AppKit event monitors: a global one for other apps, and a local one for Voca's
//! own windows (the setup guide's practice box). Watching keys pressed in other apps needs the
//! Accessibility permission. The monitors only report what happened; `shortcut::on_fn_input`
//! and `shortcut::FnTracker` decide what it means.
//!
//! Fn + the key under Esc switches the dictation language. Monitors can only watch, so that key
//! would also type its character into the app; a CoreGraphics event tap (on its own thread)
//! catches it first and keeps it from typing. Without the tap (macOS refused it), the monitors
//! still switch the language.

use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicPtr, Ordering},
    },
};

use block2::RcBlock;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventType};
use tauri::AppHandle;

use super::keyboard;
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
            handle_event(&app, unsafe { event.as_ref() });
        });
        let app = handle.clone();
        let local = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: as above.
            handle_event(&app, unsafe { event.as_ref() });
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

        let _ = APP.set(handle.clone());
        if let Err(err) = std::thread::Builder::new()
            .name("voca-key-tap".into())
            .spawn(run_key_tap)
        {
            log::warn!("Couldn't start the keyboard tap: {err}");
        }
    })
    .map_err(|err| format!("Couldn't start watching the Fn key: {err}"))
}

fn handle_event(app: &AppHandle, event: &NSEvent) {
    // Fn + the key under Esc: the tap handles it if it runs; otherwise switch here.
    if event.r#type() == NSEventType::KeyDown
        && is_language_key(event.keyCode())
        && event
            .modifierFlags()
            .contains(NSEventModifierFlags::Function)
    {
        if !TAP_ACTIVE.load(Ordering::SeqCst) && !event.isARepeat() {
            shortcut::on_language_key(app);
        }
        return;
    }
    if let Some(input) = input_of(event) {
        shortcut::on_fn_input(app, input);
    }
}

/// The key under Esc: ` on US (ANSI) keyboards, § on European (ISO) ones. Some ISO keyboards
/// report the two codes swapped (the other one is the key next to the left Shift), so both count.
const LANGUAGE_KEYS: [u16; 2] = [0x32, 0x0A];

fn is_language_key(code: u16) -> bool {
    LANGUAGE_KEYS.contains(&code)
}

// The keyboard tap: CoreGraphics (a stable C API).
type CGEventRef = *mut c_void;
type CFMachPortRef = *mut c_void;
type TapCallback = extern "C" fn(*mut c_void, u32, CGEventRef, *mut c_void) -> CGEventRef;

const SESSION_EVENT_TAP: u32 = 1;
const HEAD_INSERT_EVENT_TAP: u32 = 0;
/// An active tap, which may drop events (needs the Accessibility permission).
const TAP_OPTION_DEFAULT: u32 = 0;
const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
const FIELD_AUTOREPEAT: u32 = 8;
const FIELD_KEYCODE: u32 = 9;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: TapCallback,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventGetIntegerValueField(event: CGEventRef, field: u32) -> i64;
    fn CGEventGetFlags(event: CGEventRef) -> u64;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFMachPortCreateRunLoopSource(
        allocator: *const c_void,
        port: CFMachPortRef,
        order: isize,
    ) -> *mut c_void;
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopRun();
    static kCFRunLoopCommonModes: *const c_void;
}

static APP: OnceLock<AppHandle> = OnceLock::new();
static TAP: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static TAP_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Runs the keyboard tap for the app's lifetime, on its own thread: a slow main thread must
/// never hold up typing in other apps.
fn run_key_tap() {
    let mask = (1 << KEY_DOWN) | (1 << KEY_UP);
    // SAFETY: plain CoreGraphics/CoreFoundation calls; the callback is a plain function.
    unsafe {
        let tap = CGEventTapCreate(
            SESSION_EVENT_TAP,
            HEAD_INSERT_EVENT_TAP,
            TAP_OPTION_DEFAULT,
            mask,
            key_tap,
            std::ptr::null_mut(),
        );
        if tap.is_null() {
            log::warn!("macOS didn't allow the keyboard tap; Fn + the key under Esc will type");
            return;
        }
        TAP.store(tap, Ordering::SeqCst);
        let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
        CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
        CGEventTapEnable(tap, true);
        TAP_ACTIVE.store(true, Ordering::SeqCst);
        CFRunLoopRun();
    }
}

/// Sees every key press before it reaches an app. Lets everything through, except the key under
/// Esc while Fn is held as the dictation shortcut: that switches the language and types nothing.
extern "C" fn key_tap(
    _proxy: *mut c_void,
    kind: u32,
    event: CGEventRef,
    _user_info: *mut c_void,
) -> CGEventRef {
    if kind == TAP_DISABLED_BY_TIMEOUT || kind == TAP_DISABLED_BY_USER_INPUT {
        // macOS switches off a tap that seemed slow; switch it back on.
        let tap = TAP.load(Ordering::SeqCst);
        if !tap.is_null() {
            // SAFETY: `tap` is the tap created above, which lives for the app's lifetime.
            unsafe { CGEventTapEnable(tap, true) };
        }
        return event;
    }
    // SAFETY: CoreGraphics passes a valid event for the duration of the call.
    let (code, flags) = unsafe {
        (
            CGEventGetIntegerValueField(event, FIELD_KEYCODE) as u16,
            CGEventGetFlags(event),
        )
    };
    let Some(app) = APP.get() else {
        return event;
    };
    if flags & keyboard::FLAG_FN == 0 || !is_language_key(code) || !shortcut::fn_listening(app) {
        return event;
    }
    // SAFETY: as above.
    let repeat = unsafe { CGEventGetIntegerValueField(event, FIELD_AUTOREPEAT) } != 0;
    if kind == KEY_DOWN && !repeat {
        shortcut::on_language_key(app);
    }
    // Dropped: the key doesn't type anything.
    std::ptr::null_mut()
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
