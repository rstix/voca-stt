//! Quiet while dictating: the Mac's sound output is muted while the shortcut is held, so music
//! or a video doesn't play over the person speaking, and unmuted when they let go. Only a mute
//! Voca made is undone: a Mac that was already muted stays muted.
//!
//! (Pausing would be nicer, but since macOS 15.4 other apps can't see what is playing, and the
//! play/pause key alone would start music when nothing was playing.)

/// The mute Voca made, if any.
#[cfg(target_os = "macos")]
static MUTED: std::sync::Mutex<Option<crate::macos::output::Muted>> = std::sync::Mutex::new(None);

/// Mutes the sound output, unless it is muted already.
pub fn mute_others() {
    #[cfg(target_os = "macos")]
    {
        let mut muted = MUTED.lock().unwrap_or_else(|poison| poison.into_inner());
        if muted.is_some() {
            return;
        }
        match crate::macos::output::mute() {
            Ok(Some(done)) => {
                log::info!("Sound output muted while dictating");
                *muted = Some(done);
            }
            Ok(None) => {}
            Err(err) => log::warn!("Couldn't mute the sound output: {err}"),
        }
    }
}

/// Unmutes the sound output, if Voca muted it.
pub fn unmute_others() {
    #[cfg(target_os = "macos")]
    {
        let muted = MUTED
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take();
        if let Some(muted) = muted {
            match crate::macos::output::unmute(muted) {
                Ok(()) => log::info!("Sound output unmuted"),
                Err(err) => log::warn!("Couldn't unmute the sound output: {err}"),
            }
        }
    }
}
