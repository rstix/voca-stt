//! Reading modifier-key state and sending ⌘V, via CoreGraphics events.
//!
//! Posting keyboard events to other apps requires the Accessibility permission; without it
//! macOS silently drops them, so callers check `permissions::accessibility_granted` first.

use std::{
    ffi::c_void,
    thread,
    time::{Duration, Instant},
};

use tauri_plugin_global_shortcut::Modifiers;

type CGEventRef = *mut c_void;
type CGEventSourceRef = *mut c_void;

const SOURCE_STATE_COMBINED_SESSION: i32 = 0;
const SOURCE_STATE_HID_SYSTEM: i32 = 1;
const HID_EVENT_TAP: u32 = 0;

const FLAG_SHIFT: u64 = 0x0002_0000;
const FLAG_CONTROL: u64 = 0x0004_0000;
const FLAG_OPTION: u64 = 0x0008_0000;
const FLAG_COMMAND: u64 = 0x0010_0000;
/// Set while the Fn (🌐) key is held.
pub const FLAG_FN: u64 = 0x0080_0000;
/// Device-specific "left ⌘" bit. Some apps only treat ⌘V as paste when it is set.
const FLAG_LEFT_COMMAND_DEVICE: u64 = 0x0000_0008;
const ALL_MODIFIERS: u64 = FLAG_SHIFT | FLAG_CONTROL | FLAG_OPTION | FLAG_COMMAND;

/// Virtual key code of the V key on the ANSI layout (same position on QWERTY and QWERTZ).
const KEY_V: u16 = 0x09;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceCreate(state_id: i32) -> CGEventSourceRef;
    fn CGEventSourceFlagsState(state_id: i32) -> u64;
    fn CGEventCreateKeyboardEvent(source: CGEventSourceRef, key: u16, key_down: bool)
    -> CGEventRef;
    fn CGEventSetFlags(event: CGEventRef, flags: u64);
    fn CGEventPost(tap: u32, event: CGEventRef);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
}

/// The CoreGraphics flags for a shortcut's modifier keys.
pub fn modifier_mask(mods: Modifiers) -> u64 {
    let mut mask = 0;
    if mods.contains(Modifiers::SHIFT) {
        mask |= FLAG_SHIFT;
    }
    if mods.contains(Modifiers::CONTROL) {
        mask |= FLAG_CONTROL;
    }
    if mods.contains(Modifiers::ALT) {
        mask |= FLAG_OPTION;
    }
    if mods.contains(Modifiers::SUPER) {
        mask |= FLAG_COMMAND;
    }
    mask
}

/// Whether all modifier keys in `mask` are physically held down right now.
pub fn modifiers_held(mask: u64) -> bool {
    mask != 0 && current_flags() & mask == mask
}

fn current_flags() -> u64 {
    unsafe { CGEventSourceFlagsState(SOURCE_STATE_HID_SYSTEM) }
}

/// Waits until the user has let go of ⌃⌥⇧⌘. Pasting while e.g. ⌥ from the dictation shortcut
/// is still held would make the app receive ⌘⌥V, which is a different command.
pub fn wait_for_modifiers_released(timeout: Duration) {
    let started = Instant::now();
    while current_flags() & ALL_MODIFIERS != 0 {
        if started.elapsed() >= timeout {
            log::warn!("Modifier keys still held after {timeout:?}; pasting anyway");
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Presses and releases ⌘V in whatever app has keyboard focus.
pub fn press_paste() -> Result<(), String> {
    let flags = FLAG_COMMAND | FLAG_LEFT_COMMAND_DEVICE;
    unsafe {
        let source = CGEventSourceCreate(SOURCE_STATE_COMBINED_SESSION);
        let key_down = CGEventCreateKeyboardEvent(source, KEY_V, true);
        let key_up = CGEventCreateKeyboardEvent(source, KEY_V, false);
        let result = if key_down.is_null() || key_up.is_null() {
            Err("macOS refused to create the paste keystroke".to_string())
        } else {
            // Explicit flags make the target app see exactly ⌘V, whatever else is held.
            CGEventSetFlags(key_down, flags);
            CGEventSetFlags(key_up, flags);
            CGEventPost(HID_EVENT_TAP, key_down);
            thread::sleep(Duration::from_millis(15));
            CGEventPost(HID_EVENT_TAP, key_up);
            Ok(())
        };
        for object in [key_down, key_up, source] {
            if !object.is_null() {
                CFRelease(object);
            }
        }
        result
    }
}
