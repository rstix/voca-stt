//! Notes in the log when the Mac goes to sleep and wakes up, so that a problem after waking up
//! (say, the shortcut doing nothing) can be matched with what happened.

use std::ptr::NonNull;

use block2::RcBlock;
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceWillSleepNotification,
};
use objc2_foundation::NSNotification;

/// Starts logging sleep and wake for the app's lifetime. Call on the main thread.
pub fn log_sleep_and_wake() {
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: the names are AppKit's constant strings.
    let events = unsafe {
        [
            (
                NSWorkspaceWillSleepNotification,
                "The Mac is going to sleep",
            ),
            (NSWorkspaceDidWakeNotification, "The Mac woke up"),
        ]
    };
    for (name, what) in events {
        let block = RcBlock::new(move |_: NonNull<NSNotification>| log::info!("{what}"));
        // SAFETY: no object filter, no queue (the block runs where AppKit posts the
        // notification), and the block only logs.
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
        };
        // Observed for the app's lifetime, so the handle is never released.
        std::mem::forget(observer);
    }
}
