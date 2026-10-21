//! Puts finished text into the app the user is typing in.
//!
//! Voca never takes keyboard focus, so the app the user was typing in still has it when the
//! text is ready. (The one time Voca's own window is the target is the setup guide's practice
//! box, which the user clicks into first.) Insertion then:
//! 1. saves what is on the clipboard,
//! 2. puts the text on the clipboard (marked so clipboard managers don't record it),
//! 3. waits for the user to let go of the shortcut's modifier keys and presses ⌘V,
//! 4. puts the old clipboard back, unless something else changed it in the meantime.
//!
//! Without the Accessibility permission (or with auto-paste turned off) the text is only copied.

use std::time::Duration;

use crate::state::Outcome;

#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct InsertOptions {
    pub auto_paste: bool,
    pub restore_clipboard: bool,
}

/// Apps read the clipboard asynchronously after ⌘V and there is no signal for "done", so the
/// old clipboard is put back after this delay. Tune it if some app pastes the old content.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const RESTORE_DELAY: Duration = Duration::from_millis(400);
/// Longest wait for the user to let go of ⌃⌥⇧⌘ before pasting anyway.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MODIFIER_RELEASE_TIMEOUT: Duration = Duration::from_millis(800);

#[cfg(target_os = "macos")]
pub fn insert_text(text: &str, options: InsertOptions) -> Result<Outcome, String> {
    use crate::macos::{keyboard, pasteboard, permissions};

    if !options.auto_paste {
        pasteboard::write_text(text, false)?;
        return Ok(Outcome::Copied);
    }
    if !permissions::accessibility_granted() {
        pasteboard::write_text(text, false)?;
        return Ok(Outcome::CopiedNeedsAccessibility);
    }

    let saved = options.restore_clipboard.then(pasteboard::snapshot);
    let change_count = pasteboard::write_text(text, saved.is_some())?;
    keyboard::wait_for_modifiers_released(MODIFIER_RELEASE_TIMEOUT);
    keyboard::press_paste()?;

    if let Some(saved) = saved {
        std::thread::sleep(RESTORE_DELAY);
        if !pasteboard::restore_if_unchanged(saved, change_count) {
            log::info!("Clipboard changed while pasting; leaving the newer content");
        }
    }
    Ok(Outcome::Pasted)
}

#[cfg(not(target_os = "macos"))]
pub fn insert_text(_text: &str, _options: InsertOptions) -> Result<Outcome, String> {
    Err("pasting into other apps is only implemented on macOS".to_string())
}

/// Copies text to the clipboard as a normal copy (used for "copy again" from Recent).
pub fn copy_text(text: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        crate::macos::pasteboard::write_text(text, false).map(|_| ())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = text;
        Err("Copying is only implemented on macOS".to_string())
    }
}
