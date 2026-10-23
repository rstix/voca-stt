//! macOS-only integrations. Everything that talks to AppKit, CoreGraphics, AVFoundation or Core
//! Audio lives here; the rest of the app calls it through small platform-neutral wrappers.

pub mod fn_key;
pub mod keyboard;
pub mod output;
pub mod pasteboard;
pub mod permissions;
pub mod power;
pub mod system_audio;
pub mod window;
