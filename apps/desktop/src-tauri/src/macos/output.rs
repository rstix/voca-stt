//! Muting the Mac's sound output while dictating (Core Audio's mute switch on the default output
//! device, the same one as the mute key).

use std::{ffi::c_void, ptr::NonNull};

use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectHasProperty, AudioObjectID, AudioObjectPropertyAddress,
    AudioObjectSetPropertyData, kAudioDevicePropertyMute,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
};

/// A device Voca muted, and the mute switches it turned on (the whole device, or each channel
/// for devices that only mute per channel).
pub struct Muted {
    device: AudioObjectID,
    elements: Vec<u32>,
}

/// Mutes the default output device. Returns `None` if it was already muted (or can't be muted),
/// so that unmuting later never turns on a sound the person had turned off.
pub fn mute() -> Result<Option<Muted>, String> {
    let device = default_output()?;
    // The whole device if it has one switch, otherwise its first two channels (left, right).
    let elements: Vec<u32> = if has_mute(device, kAudioObjectPropertyElementMain) {
        vec![kAudioObjectPropertyElementMain]
    } else {
        [1, 2]
            .into_iter()
            .filter(|&element| has_mute(device, element))
            .collect()
    };
    if elements.is_empty() {
        log::info!("The sound output can't be muted");
        return Ok(None);
    }
    if elements.iter().all(|&element| is_muted(device, element)) {
        return Ok(None);
    }
    for &element in &elements {
        set_mute(device, element, true)?;
    }
    Ok(Some(Muted { device, elements }))
}

/// Turns the sound back on.
pub fn unmute(muted: Muted) -> Result<(), String> {
    for &element in &muted.elements {
        set_mute(muted.device, element, false)?;
    }
    Ok(())
}

fn address(selector: u32, scope: u32, element: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: element,
    }
}

fn default_output() -> Result<AudioObjectID, String> {
    let address = address(
        kAudioHardwarePropertyDefaultOutputDevice,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    );
    let mut device: AudioObjectID = 0;
    let mut size = size_of::<AudioObjectID>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            kAudioObjectSystemObject as AudioObjectID,
            NonNull::from(&address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut device).cast::<c_void>(),
        )
    };
    if status != 0 || device == 0 {
        return Err(format!("no sound output found (error {status})"));
    }
    Ok(device)
}

fn has_mute(device: AudioObjectID, element: u32) -> bool {
    let address = address(
        kAudioDevicePropertyMute,
        kAudioObjectPropertyScopeOutput,
        element,
    );
    unsafe { AudioObjectHasProperty(device, NonNull::from(&address)) }
}

fn is_muted(device: AudioObjectID, element: u32) -> bool {
    let address = address(
        kAudioDevicePropertyMute,
        kAudioObjectPropertyScopeOutput,
        element,
    );
    let mut muted: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            device,
            NonNull::from(&address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut muted).cast::<c_void>(),
        )
    };
    status == 0 && muted != 0
}

fn set_mute(device: AudioObjectID, element: u32, mute: bool) -> Result<(), String> {
    let address = address(
        kAudioDevicePropertyMute,
        kAudioObjectPropertyScopeOutput,
        element,
    );
    let mut value: u32 = mute.into();
    let status = unsafe {
        AudioObjectSetPropertyData(
            device,
            NonNull::from(&address),
            0,
            std::ptr::null(),
            size_of::<u32>() as u32,
            NonNull::from(&mut value).cast::<c_void>(),
        )
    };
    if status != 0 {
        return Err(format!("couldn't change the mute switch (error {status})"));
    }
    Ok(())
}
