//! The two macOS permissions Voca needs:
//! - **Microphone**, to record while the shortcut is held.
//! - **Accessibility**, to press ⌘V in other apps. Without it, text is copied instead of pasted.

use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
pub use crate::macos::permissions::{
    accessibility_granted, microphone, prompt_accessibility, request_microphone,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum PermissionState {
    Granted,
    Denied,
    /// Blocked by a device-management profile; the user can't change it.
    Restricted,
    /// Not asked yet.
    NotDetermined,
    /// Not applicable on this platform.
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Permissions {
    pub microphone: PermissionState,
    pub accessibility: PermissionState,
}

impl Permissions {
    pub fn all_granted(&self) -> bool {
        [self.microphone, self.accessibility].iter().all(|state| {
            matches!(
                state,
                PermissionState::Granted | PermissionState::Unsupported
            )
        })
    }
}

pub fn check() -> Permissions {
    Permissions {
        microphone: microphone(),
        accessibility: if cfg!(target_os = "macos") {
            if accessibility_granted() {
                PermissionState::Granted
            } else {
                PermissionState::Denied
            }
        } else {
            PermissionState::Unsupported
        },
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrivacyPane {
    Microphone,
    Accessibility,
}

/// Opens the matching page in System Settings → Privacy & Security.
pub fn open_privacy_settings(pane: PrivacyPane) -> Result<(), String> {
    let anchor = match pane {
        PrivacyPane::Microphone => "Privacy_Microphone",
        PrivacyPane::Accessibility => "Privacy_Accessibility",
    };
    if !cfg!(target_os = "macos") {
        return Err("System Settings is only available on macOS".to_string());
    }
    std::process::Command::new("open")
        .arg(format!(
            "x-apple.systempreferences:com.apple.preference.security?{anchor}"
        ))
        .status()
        .map(|_| ())
        .map_err(|err| format!("Couldn't open System Settings: {err}"))
}

#[cfg(not(target_os = "macos"))]
pub fn microphone() -> PermissionState {
    PermissionState::Unsupported
}

#[cfg(not(target_os = "macos"))]
pub fn accessibility_granted() -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
pub fn request_microphone(done: impl FnOnce(bool) + Send + 'static) {
    done(true);
}

#[cfg(not(target_os = "macos"))]
pub fn prompt_accessibility() -> bool {
    false
}
