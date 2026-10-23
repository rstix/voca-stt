//! The global hold-to-talk shortcut: a key combination such as ⌃⌥Space, or (on macOS) holding
//! the Fn (🌐) key on its own.
//!
//! The global-shortcut plugin reports both press and release for key combinations, which is all
//! hold-to-talk needs. It can't register Fn on its own, so for Fn, `macos::fn_key` watches
//! modifier changes and reports them to [`on_fn_input`]; [`FnTracker`] decides what they mean.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering},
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
/// The setting for holding the Fn (🌐) key on its own.
pub const FN: &str = "Fn";

pub fn is_fn(accelerator: &str) -> bool {
    accelerator == FN
}

/// The currently active dictation shortcut.
///
/// The shortcut handler runs on the main thread, and registering a shortcut waits for the main
/// thread, so the handler only ever reads the atomic id and never waits on a lock.
#[derive(Default)]
pub struct ActiveShortcut {
    shortcut: Mutex<Option<Shortcut>>,
    id: AtomicU32,
    suspended: AtomicBool,
    /// Holding Fn is the shortcut (instead of `shortcut`).
    fn_key: AtomicBool,
    /// The language shortcut, if one is set, and its id for the handler.
    language: Mutex<Option<Shortcut>>,
    language_id: AtomicU32,
}

impl ActiveShortcut {
    pub fn is_fn(&self) -> bool {
        self.fn_key.load(Ordering::SeqCst)
    }

    /// Whether Fn presses should start dictations right now.
    fn fn_listening(&self) -> bool {
        self.is_fn() && !self.suspended.load(Ordering::SeqCst)
    }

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

    fn set_language(&self, shortcut: Option<Shortcut>) {
        *self.language.lock().unwrap() = shortcut;
        self.language_id
            .store(shortcut.map_or(0, |s| s.id()), Ordering::SeqCst);
    }

    fn matches_language(&self, shortcut: &Shortcut) -> bool {
        self.language_id.load(Ordering::SeqCst) == shortcut.id()
    }
}

/// Checks a shortcut setting: Fn (macOS only), or a key combination that doesn't get in the way
/// of typing.
pub fn validate(accelerator: &str) -> Result<(), String> {
    if is_fn(accelerator) {
        return if cfg!(target_os = "macos") {
            Ok(())
        } else {
            Err("Holding Fn as the shortcut only works on macOS.".to_string())
        };
    }
    parse(accelerator).map(|_| ())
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
    if is_fn(accelerator) {
        return "Fn (🌐)".to_string();
    }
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
    if is_fn(accelerator) {
        return activate_fn(app);
    }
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
    active.fn_key.store(false, Ordering::SeqCst);
    log::info!("Dictation shortcut set to {}", display(accelerator));
    Ok(())
}

/// Makes holding Fn the dictation shortcut. Needs the Accessibility permission, which macOS
/// requires for watching keys pressed in other apps.
fn activate_fn(app: &AppHandle) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("Holding Fn as the shortcut only works on macOS.".to_string());
    }
    if !crate::permissions::accessibility_granted() {
        return Err(
            "Holding Fn needs the Accessibility permission. Allow it, then choose Fn again."
                .to_string(),
        );
    }
    #[cfg(target_os = "macos")]
    crate::macos::fn_key::install(app)?;

    let state = app.state::<AppState>();
    let active = &state.shortcut;
    let suspended = active.suspended.swap(false, Ordering::SeqCst);
    if let Some(old) = active.get().filter(|_| !suspended) {
        let _ = app.global_shortcut().unregister(old);
    }
    active.set(None);
    active.fn_key.store(true, Ordering::SeqCst);
    log::info!("Dictation shortcut set to {}", display(FN));
    Ok(())
}

/// Makes `accelerator` the language shortcut (empty: none), replacing the previous one. If it
/// can't be registered, the previous one stays.
pub fn activate_language(app: &AppHandle, accelerator: &str) -> Result<(), String> {
    let new = if accelerator.is_empty() {
        None
    } else {
        Some(parse(accelerator)?)
    };
    let state = app.state::<AppState>();
    let active = &state.shortcut;
    let old = *active.language.lock().unwrap();
    if old.map(|s| s.id()) == new.map(|s| s.id()) {
        return Ok(());
    }
    let plugin = app.global_shortcut();
    if let Some(old) = old {
        let _ = plugin.unregister(old);
    }
    if let Some(new) = new
        && let Err(err) = plugin.register(new)
    {
        if let Some(old) = old {
            let _ = plugin.register(old);
        }
        return Err(format!(
            "Couldn't use {} to switch languages ({err}). Another app may already be using it.",
            display(accelerator)
        ));
    }
    active.set_language(new);
    match new {
        Some(_) => log::info!("Language shortcut set to {}", display(accelerator)),
        None => log::info!("Language shortcut removed"),
    }
    Ok(())
}

/// Temporarily turns the shortcut off, so the settings window can record a new one.
pub fn set_suspended(app: &AppHandle, suspended: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    let active = &state.shortcut;
    if active.is_fn() {
        // Nothing to unregister: the Fn monitor just ignores the key while suspended.
        active.suspended.store(suspended, Ordering::SeqCst);
        return Ok(());
    }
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
    if state.shortcut.matches_language(shortcut) {
        let picking = state.shortcut.suspended.load(Ordering::SeqCst);
        if event.state == ShortcutState::Pressed && !picking {
            // Settings changes must not run on the main thread (this handler's thread).
            let app = app.clone();
            std::thread::spawn(move || {
                if let Err(err) = crate::app_state::switch_language(&app) {
                    log::warn!("Couldn't switch language: {err}");
                }
            });
        }
        return;
    }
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

/// What the keyboard did, as far as holding Fn is concerned.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum KeyInput {
    /// Modifier keys changed: whether Fn, and any of ⇧⌃⌥⌘, are now held.
    Modifiers { fn_down: bool, others_down: bool },
    /// Any other key was pressed.
    Key,
}

/// What holding Fn means for dictation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FnAction {
    Press,
    Release,
    /// Fn turned out to be part of a key combination (Fn+⌫, ⌘Fn…).
    Combined,
}

/// Follows the Fn key from the modifier changes and key presses macOS reports. Pure, so the
/// rules are unit-tested; the state lives in an atomic because the monitor runs on the main
/// thread, which must never wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FnTracker {
    /// Fn is up.
    Up,
    /// Fn is held on its own: a dictation.
    Held,
    /// Fn is held as part of a key combination: not a dictation until Fn goes up again.
    Combined,
}

impl FnTracker {
    pub fn next(self, input: KeyInput) -> (FnTracker, Option<FnAction>) {
        use FnTracker::*;
        match (self, input) {
            (
                Up,
                KeyInput::Modifiers {
                    fn_down: true,
                    others_down: false,
                },
            ) => (Held, Some(FnAction::Press)),
            // Fn added to ⌘ or another modifier: someone else's shortcut.
            (
                Up,
                KeyInput::Modifiers {
                    fn_down: true,
                    others_down: true,
                },
            ) => (Combined, None),
            (
                Held,
                KeyInput::Modifiers {
                    fn_down: true,
                    others_down: true,
                },
            )
            | (Held, KeyInput::Key) => (Combined, Some(FnAction::Combined)),
            // Releasing Fn always ends the press. If the recording was already cancelled (or never
            // started), the state machine ignores the release.
            (Held | Combined, KeyInput::Modifiers { fn_down: false, .. }) => {
                (Up, Some(FnAction::Release))
            }
            (state, _) => (state, None),
        }
    }

    fn to_u8(self) -> u8 {
        self as u8
    }

    fn from_u8(value: u8) -> FnTracker {
        match value {
            1 => FnTracker::Held,
            2 => FnTracker::Combined,
            _ => FnTracker::Up,
        }
    }
}

static FN_STATE: AtomicU8 = AtomicU8::new(0);

/// Called by the Fn key monitor (on the main thread) for every modifier change and key press.
/// Takes no locks: it only reads atomics and sends to the controller.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn on_fn_input(app: &AppHandle, input: KeyInput) {
    let current = FnTracker::from_u8(FN_STATE.load(Ordering::SeqCst));
    let (next, action) = current.next(input);
    FN_STATE.store(next.to_u8(), Ordering::SeqCst);

    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let Some(action) = action.filter(|_| state.shortcut.fn_listening()) else {
        return;
    };
    let at = Instant::now();
    match action {
        FnAction::Press => state.controller.shortcut_pressed(at),
        FnAction::Release => state
            .controller
            .send(Event::ShortcutReleased { session: None, at }),
        FnAction::Combined => state.controller.send(Event::ShortcutCombined { at }),
    }
}

/// Whether holding Fn is the dictation shortcut right now (for the keyboard tap in
/// `macos::fn_key`, which decides whether the key under Esc belongs to Voca).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn fn_listening(app: &AppHandle) -> bool {
    app.try_state::<AppState>()
        .is_some_and(|state| state.shortcut.fn_listening())
}

/// Fn + the key under Esc: switch to the other language of the pair, also for the dictation
/// being recorded. Called on the main thread or the keyboard tap's, so it takes no locks: the
/// switch runs on its own thread (settings changes must not run on the main thread).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn on_language_key(app: &AppHandle) {
    if !fn_listening(app) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(err) = crate::app_state::switch_language(&app) {
            log::warn!("Couldn't switch language: {err}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(fn_down: bool, others_down: bool) -> KeyInput {
        KeyInput::Modifiers {
            fn_down,
            others_down,
        }
    }

    /// Feeds inputs to a tracker starting at Up and returns the actions.
    fn actions(inputs: &[KeyInput]) -> Vec<FnAction> {
        let mut tracker = FnTracker::Up;
        let mut actions = Vec::new();
        for &input in inputs {
            let (next, action) = tracker.next(input);
            tracker = next;
            actions.extend(action);
        }
        actions
    }

    #[test]
    fn holding_fn_alone_is_a_dictation() {
        assert_eq!(
            actions(&[mods(true, false), mods(false, false)]),
            [FnAction::Press, FnAction::Release]
        );
    }

    #[test]
    fn fn_with_another_key_is_a_key_combination() {
        // Fn+⌫ (forward delete) or Fn+← (Home): the press is taken back.
        assert_eq!(
            actions(&[
                mods(true, false),
                KeyInput::Key,
                KeyInput::Key,
                mods(false, false)
            ]),
            [FnAction::Press, FnAction::Combined, FnAction::Release]
        );
        // Adding ⌘ while holding Fn.
        assert_eq!(
            actions(&[
                mods(true, false),
                mods(true, true),
                mods(true, false),
                mods(false, false)
            ]),
            [FnAction::Press, FnAction::Combined, FnAction::Release]
        );
    }

    #[test]
    fn fn_added_to_other_modifiers_is_not_a_dictation() {
        // ⌘ held, then Fn, then ⌘ let go while Fn is still down: never a press.
        assert_eq!(
            actions(&[
                mods(false, true),
                mods(true, true),
                mods(true, false),
                mods(false, false)
            ]),
            [FnAction::Release]
        );
    }

    #[test]
    fn other_keys_and_modifiers_alone_do_nothing() {
        // Arrow keys report the Fn flag in their key events, but no Fn modifier change.
        assert!(actions(&[KeyInput::Key, mods(false, true), mods(false, false)]).is_empty());
    }

    #[test]
    fn fn_is_valid_only_on_macos() {
        assert_eq!(validate(FN).is_ok(), cfg!(target_os = "macos"));
        assert!(validate(DEFAULT).is_ok());
        assert!(validate("A").is_err());
        assert_eq!(display(FN), "Fn (🌐)");
    }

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
