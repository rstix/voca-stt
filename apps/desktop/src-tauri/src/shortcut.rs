//! The global hold-to-talk shortcut.
//!
//! The global-shortcut plugin reports both press and release for key combinations such as
//! ⌃⌥Space, which is all hold-to-talk needs. Single modifier keys (holding Fn or Right ⌥ on
//! their own) are not supported by the underlying macOS API.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Instant,
};

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{
    Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutEvent, ShortcutState,
};

use crate::{app_state::AppState, state::Event};

/// ⌃⌥Space. Avoids ⌃Space, which macOS uses to switch keyboard layouts.
pub const DEFAULT: &str = "Control+Alt+Space";

/// The currently active dictation shortcut.
///
/// The shortcut handler runs on the main thread, and registering a shortcut waits for the main
/// thread, so the handler only ever reads the atomic id and never waits on a lock.
#[derive(Default)]
pub struct ActiveShortcut {
    shortcut: Mutex<Option<Shortcut>>,
    id: AtomicU32,
    suspended: AtomicBool,
}

impl ActiveShortcut {
    pub fn get(&self) -> Option<Shortcut> {
        *self.shortcut.lock().unwrap()
    }

    fn set(&self, shortcut: Option<Shortcut>) {
        *self.shortcut.lock().unwrap() = shortcut;
        self.id
            .store(shortcut.map_or(0, |s| s.id()), Ordering::SeqCst);
    }

    fn matches(&self, shortcut: &Shortcut) -> bool {
        self.id.load(Ordering::SeqCst) == shortcut.id()
    }
}

/// Parses an accelerator such as `Control+Alt+Space`, rejecting combinations that would get in
/// the way of normal typing.
pub fn parse(accelerator: &str) -> Result<Shortcut, String> {
    let shortcut: Shortcut = accelerator
        .parse()
        .map_err(|err| format!("“{accelerator}” is not a valid shortcut ({err})."))?;
    let has_typing_safe_modifier = shortcut
        .mods
        .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER);
    if !has_typing_safe_modifier && !is_function_key(shortcut.key) {
        return Err(
            "Include ⌃ Control, ⌥ Option or ⌘ Command (or use an F-key) so the shortcut doesn't get in the way of typing."
                .to_string(),
        );
    }
    Ok(shortcut)
}

fn is_function_key(key: Code) -> bool {
    use Code::*;
    matches!(
        key,
        F1 | F2
            | F3
            | F4
            | F5
            | F6
            | F7
            | F8
            | F9
            | F10
            | F11
            | F12
            | F13
            | F14
            | F15
            | F16
            | F17
            | F18
            | F19
            | F20
            | F21
            | F22
            | F23
            | F24
    )
}

/// Human-readable form for menus, e.g. `⌃⌥Space`.
pub fn display(accelerator: &str) -> String {
    let Ok(shortcut) = accelerator.parse::<Shortcut>() else {
        return accelerator.to_string();
    };
    let mut label = String::new();
    for (modifier, symbol) in [
        (Modifiers::CONTROL, '⌃'),
        (Modifiers::ALT, '⌥'),
        (Modifiers::SHIFT, '⇧'),
        (Modifiers::SUPER, '⌘'),
    ] {
        if shortcut.mods.contains(modifier) {
            label.push(symbol);
        }
    }
    let key = shortcut.key.to_string();
    let key = key
        .strip_prefix("Key")
        .or_else(|| key.strip_prefix("Digit"))
        .unwrap_or(&key);
    label.push_str(key);
    label
}

/// Makes `accelerator` the dictation shortcut, replacing the previous one. If the new shortcut
/// can't be registered (for example because another app owns it), the old one stays active.
pub fn activate(app: &AppHandle, accelerator: &str) -> Result<(), String> {
    let new = parse(accelerator)?;
    let state = app.state::<AppState>();
    let active = &state.shortcut;
    let old = active.get();
    let suspended = active.suspended.swap(false, Ordering::SeqCst);
    let plugin = app.global_shortcut();

    if old.is_some_and(|old| old.id() == new.id()) && !suspended {
        return Ok(());
    }
    if let Some(old) = old.filter(|_| !suspended) {
        let _ = plugin.unregister(old);
    }
    if let Err(err) = plugin.register(new) {
        if let Some(old) = old {
            let _ = plugin.register(old);
        }
        return Err(format!(
            "Couldn't use {} as the shortcut ({err}). Another app may already be using it.",
            display(accelerator)
        ));
    }
    active.set(Some(new));
    log::info!("Dictation shortcut set to {}", display(accelerator));
    Ok(())
}

/// Temporarily turns the shortcut off, so the settings window can record a new one.
pub fn set_suspended(app: &AppHandle, suspended: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    let active = &state.shortcut;
    let Some(shortcut) = active.get() else {
        return Ok(());
    };
    if active.suspended.swap(suspended, Ordering::SeqCst) == suspended {
        return Ok(());
    }
    let plugin = app.global_shortcut();
    if suspended {
        return plugin.unregister(shortcut).map_err(|err| err.to_string());
    }
    if let Err(err) = plugin.register(shortcut) {
        // Still not registered: keep it marked as suspended and report the problem, so the
        // next settings change retries instead of dictation silently staying off.
        active.suspended.store(true, Ordering::SeqCst);
        let message = format!(
            "Couldn't turn the shortcut back on ({err}). Another app may have taken it; pick another one."
        );
        *state.shortcut_error.lock().unwrap() = Some(message.clone());
        crate::tray::refresh(app);
        return Err(message);
    }
    Ok(())
}

/// Global shortcut handler (runs on the main thread). Forwards presses and releases of the
/// dictation shortcut to the controller. Takes no locks: it only reads the atomic shortcut id.
pub fn on_event(app: &AppHandle, shortcut: &Shortcut, event: ShortcutEvent) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if !state.shortcut.matches(shortcut) {
        return;
    }
    let at = Instant::now();
    match event.state {
        ShortcutState::Pressed => state.controller.shortcut_pressed(at),
        ShortcutState::Released => state
            .controller
            .send(Event::ShortcutReleased { session: None, at }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_modifier_combinations_and_function_keys() {
        assert!(parse(DEFAULT).is_ok());
        assert!(parse("Super+Shift+D").is_ok());
        assert!(parse("F13").is_ok());
    }

    #[test]
    fn rejects_shortcuts_that_would_steal_normal_typing() {
        assert!(parse("A").is_err());
        assert!(parse("Shift+Space").is_err());
        assert!(parse("Control+").is_err());
        assert!(parse("Hyper+Space").is_err());
    }

    #[test]
    fn displays_with_mac_symbols() {
        assert_eq!(display(DEFAULT), "⌃⌥Space");
        assert_eq!(display("Super+Shift+KeyD"), "⇧⌘D");
        assert_eq!(display("Control+Digit1"), "⌃1");
    }
}
