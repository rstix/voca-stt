//! Microphone (AVFoundation) and Accessibility (ApplicationServices) permission checks.

use std::{ffi::c_void, sync::Mutex};

use block2::RcBlock;
use objc2::{rc::autoreleasepool, runtime::Bool};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_foundation::{NSDictionary, NSNumber, NSString};

use crate::permissions::PermissionState;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
    static kAXTrustedCheckOptionPrompt: *const c_void;
}

pub fn microphone() -> PermissionState {
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        return PermissionState::Unsupported;
    };
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) };
    if status == AVAuthorizationStatus::Authorized {
        PermissionState::Granted
    } else if status == AVAuthorizationStatus::Denied {
        PermissionState::Denied
    } else if status == AVAuthorizationStatus::Restricted {
        PermissionState::Restricted
    } else {
        PermissionState::NotDetermined
    }
}

/// Shows the system microphone prompt (only the first time; afterwards macOS answers directly).
pub fn request_microphone(done: impl FnOnce(bool) + Send + 'static) {
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        done(false);
        return;
    };
    let done = Mutex::new(Some(done));
    let handler: RcBlock<dyn Fn(Bool)> = RcBlock::new(move |granted: Bool| {
        if let Some(done) = done.lock().unwrap().take() {
            done(granted.as_bool());
        }
    });
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &handler) };
}

pub fn accessibility_granted() -> bool {
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Shows the system "Voca would like to control this computer" prompt and adds Voca to the
/// Accessibility list in System Settings, so the user only has to flip the switch.
pub fn prompt_accessibility() -> bool {
    autoreleasepool(|_| {
        // kAXTrustedCheckOptionPrompt is a CFString, toll-free bridged to NSString.
        let key = unsafe { &*kAXTrustedCheckOptionPrompt.cast::<NSString>() };
        let yes = NSNumber::new_bool(true);
        let options = NSDictionary::from_slices(&[key], &[&*yes]);
        let options_ptr: *const NSDictionary<NSString, NSNumber> = &*options;
        unsafe { AXIsProcessTrustedWithOptions(options_ptr.cast()) != 0 }
    })
}
