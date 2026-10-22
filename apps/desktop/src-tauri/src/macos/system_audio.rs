//! Recording the Mac's own audio (the other people in a call) for meeting notes, with a Core Audio
//! process tap (macOS 14.2 and later).
//!
//! A tap mixes what every app plays into one stereo stream, whichever speakers or headphones it
//! goes to. Core Audio only lets an app record a tap through an aggregate device: a virtual device
//! that Voca creates privately (no other app sees it) with the tap as its input. cpal then records
//! from that device like from a microphone, found by its UID. Both are removed when the
//! [`ComputerAudio`] is dropped.
//!
//! The first time, macOS asks whether Voca may record other apps' audio (the
//! `NSAudioCaptureUsageDescription` in Info.plist). If the person says no, the tap records
//! silence, which the meeting notes notice.
//!
//! Modelled on cpal's own loopback recording (`cpal/src/host/coreaudio/macos/loopback.rs`), which
//! taps one output device; this taps all of them.

use std::{
    ptr::NonNull,
    sync::atomic::{AtomicU32, Ordering},
};

use objc2::{AnyThread, rc::Retained};
use objc2_core_audio::{
    AudioHardwareCreateAggregateDevice, AudioHardwareCreateProcessTap,
    AudioHardwareDestroyAggregateDevice, AudioHardwareDestroyProcessTap, AudioObjectID,
    CATapDescription, CATapMuteBehavior, kAudioAggregateDeviceIsPrivateKey,
    kAudioAggregateDeviceNameKey, kAudioAggregateDeviceTapAutoStartKey,
    kAudioAggregateDeviceTapListKey, kAudioAggregateDeviceUIDKey, kAudioSubTapDriftCompensationKey,
    kAudioSubTapUIDKey,
};
use objc2_core_foundation::CFDictionary;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSObject, NSString};

/// Tells apart the devices of several recordings in one run of Voca.
static NEXT: AtomicU32 = AtomicU32::new(0);

/// A tap on everything the Mac plays, and the private device that records it.
pub struct ComputerAudio {
    tap: AudioObjectID,
    device: AudioObjectID,
    /// The device's UID, which cpal uses as its id.
    pub uid: String,
}

impl ComputerAudio {
    pub fn create() -> Result<ComputerAudio, String> {
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let uid = format!(
            "com.vocastt.desktop.computer-audio.{}.{number}",
            std::process::id()
        );

        // A stereo mix of every app's audio (excluding none). "Unmuted": the person still hears it.
        let description = unsafe {
            CATapDescription::initStereoGlobalTapButExcludeProcesses(
                CATapDescription::alloc(),
                &NSArray::new(),
            )
        };
        unsafe {
            description.setName(&NSString::from_str("Voca meeting notes"));
            description.setPrivate(true);
            description.setMuteBehavior(CATapMuteBehavior::Unmuted);
        }
        let mut tap: AudioObjectID = 0;
        let status = unsafe { AudioHardwareCreateProcessTap(Some(&description), &mut tap) };
        if status != 0 {
            return Err(format!(
                "macOS didn't let Voca record your Mac's audio (error {status}). Check that Voca \
                 is allowed in System Settings → Privacy & Security → Screen & System Audio \
                 Recording, then start a new meeting."
            ));
        }
        let tap_uid = unsafe { description.UUID().UUIDString() };

        let dictionary = device_properties(tap_uid, &uid);
        // NSDictionary and CFDictionary are the same object ("toll-free bridged").
        let properties: &CFDictionary = unsafe { &*Retained::as_ptr(&dictionary).cast() };
        let mut device: AudioObjectID = 0;
        let status =
            unsafe { AudioHardwareCreateAggregateDevice(properties, NonNull::from(&mut device)) };
        if status != 0 {
            unsafe { AudioHardwareDestroyProcessTap(tap) };
            return Err(format!(
                "Couldn't set up the recording of your Mac's audio (error {status}). Start a new \
                 meeting; if it keeps happening, restart your Mac."
            ));
        }
        Ok(ComputerAudio { tap, device, uid })
    }
}

impl Drop for ComputerAudio {
    fn drop(&mut self) {
        // Errors are ignored: there is nothing left to do about them.
        unsafe {
            AudioHardwareDestroyAggregateDevice(self.device);
            AudioHardwareDestroyProcessTap(self.tap);
        }
    }
}

/// The aggregate device's description, as in Objective-C:
///
/// ```text
/// @{ kAudioAggregateDeviceNameKey: @"Voca meeting notes",
///    kAudioAggregateDeviceUIDKey: uid,
///    kAudioAggregateDeviceTapListKey: @[ @{ kAudioSubTapUIDKey: tapUID,
///                                           kAudioSubTapDriftCompensationKey: @YES } ],
///    kAudioAggregateDeviceTapAutoStartKey: @YES,
///    kAudioAggregateDeviceIsPrivateKey: @YES }
/// ```
fn device_properties(
    tap_uid: Retained<NSString>,
    uid: &str,
) -> Retained<NSDictionary<NSString, NSObject>> {
    let yes = || Retained::into_super(Retained::into_super(NSNumber::new_bool(true)));
    let tap = NSDictionary::<NSString, NSObject>::from_retained_objects(
        &[
            &*key(kAudioSubTapUIDKey),
            &*key(kAudioSubTapDriftCompensationKey),
        ],
        &[Retained::into_super(tap_uid), yes()],
    );
    let taps = NSArray::from_retained_slice(&[tap]);
    NSDictionary::from_retained_objects(
        &[
            &*key(kAudioAggregateDeviceNameKey),
            &*key(kAudioAggregateDeviceUIDKey),
            &*key(kAudioAggregateDeviceTapListKey),
            &*key(kAudioAggregateDeviceTapAutoStartKey),
            &*key(kAudioAggregateDeviceIsPrivateKey),
        ],
        &[
            Retained::into_super(NSString::from_str("Voca meeting notes")),
            Retained::into_super(NSString::from_str(uid)),
            Retained::into_super(taps),
            yes(),
            yes(),
        ],
    )
}

fn key(name: &std::ffi::CStr) -> Retained<NSString> {
    NSString::from_str(&name.to_string_lossy())
}
