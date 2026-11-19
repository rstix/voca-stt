//! Runs the dictation state machine on its own thread and carries out its effects: starting and
//! stopping the microphone, transcribing, pasting, and keeping the UI in sync.
//!
//! Everything arrives as an [`Event`] on one channel and is handled in order, so there are no
//! races between the shortcut, the audio thread, background work and timers.

use std::{
    collections::VecDeque,
    panic::{self, AssertUnwindSafe},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use tauri::{AppHandle, Emitter, Manager};

use crate::{
    app_state::{self, events},
    audio::{ErrorHandler, Recorder},
    insert,
    meetings::Meetings,
    output,
    permissions::{self, PermissionState},
    state::{Effect, Event, MAX_RECORDING, MIN_RECORDING, Machine, SessionId, State, StateView},
    transcribe, windows,
};

/// While recording: how often the input level goes to the indicator and the key state is checked.
const TICK: Duration = Duration::from_millis(50);

#[derive(Clone)]
pub struct Controller {
    sender: mpsc::Sender<Message>,
}

enum Message {
    Event(Event),
    /// The shortcut went down. Sent from the main thread, which must not take locks, so the
    /// dictation language is looked up here on the controller thread instead.
    ShortcutPressed {
        at: Instant,
    },
}

impl Controller {
    pub fn spawn(app: AppHandle) -> Controller {
        let (sender, receiver) = mpsc::channel();
        let worker = Worker {
            app,
            machine: Machine::default(),
            sender: sender.clone(),
            recorder: None,
            remembered: false,
            level: Arc::new(AtomicU32::new(0)),
            clear_at: None,
            watchdog: None,
            published: StateView::Idle,
            published_retry: false,
            quiet_checked: false,
        };
        thread::Builder::new()
            .name("voca-controller".into())
            .spawn(move || worker.run(receiver))
            .expect("failed to spawn controller thread");
        Controller { sender }
    }

    pub fn send(&self, event: Event) {
        self.post(Message::Event(event));
    }

    pub fn shortcut_pressed(&self, at: Instant) {
        // Logged here, before the controller sees it: if dictation ever hangs, the log shows
        // presses arriving with nothing happening after them.
        log::info!("Shortcut pressed");
        self.post(Message::ShortcutPressed { at });
    }

    fn post(&self, message: Message) {
        if self.sender.send(message).is_err() {
            log::error!("Dictation controller has stopped");
        }
    }
}

struct Worker {
    app: AppHandle,
    machine: Machine,
    /// For background work to report back on.
    sender: mpsc::Sender<Message>,
    recorder: Option<(SessionId, Recorder)>,
    /// Whether the dictation being inserted was saved to Recent.
    remembered: bool,
    level: Arc<AtomicU32>,
    /// When to send `DisplayElapsed` for the result currently on screen.
    clear_at: Option<(SessionId, Instant)>,
    watchdog: Option<watchdog::Watchdog>,
    published: StateView,
    /// Whether the menu currently offers "Retry Last Dictation".
    published_retry: bool,
    /// Whether this recording has been checked for muting the Mac's sound.
    quiet_checked: bool,
}

impl Worker {
    fn run(mut self, receiver: mpsc::Receiver<Message>) {
        loop {
            let message = match self.wait_time() {
                None => match receiver.recv() {
                    Ok(message) => Some(message),
                    Err(_) => return,
                },
                Some(timeout) => match receiver.recv_timeout(timeout) {
                    Ok(message) => Some(message),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
            };
            // A crash (panic) while handling one event must not end dictation for the rest of
            // the session: without this, every later press would do nothing.
            let handled = panic::catch_unwind(AssertUnwindSafe(|| {
                match message {
                    Some(Message::Event(event)) => self.dispatch(event),
                    Some(Message::ShortcutPressed { at }) => {
                        let language = app_state::language(&self.app);
                        self.dispatch(Event::ShortcutPressed { language, at });
                    }
                    None => {}
                }
                self.tick();
            }));
            if handled.is_err() {
                self.start_over();
            }
        }
    }

    /// After a crash: drops whatever was going on, so the next press starts a new dictation.
    fn start_over(&mut self) {
        log::error!("Dictation crashed; starting over");
        if let Some((_, recorder)) = self.recorder.take() {
            discard(recorder);
        }
        self.watchdog = None;
        self.clear_at = None;
        self.machine.start_over();
        if panic::catch_unwind(AssertUnwindSafe(|| self.publish())).is_err() {
            log::error!("Couldn't update the status after the crash");
        }
    }

    /// How long to wait for the next event before running [`Worker::tick`]; `None` = no timers.
    fn wait_time(&self) -> Option<Duration> {
        let recording = matches!(self.machine.state(), State::Recording { .. }).then_some(TICK);
        let clear = self
            .clear_at
            .map(|(_, at)| at.saturating_duration_since(Instant::now()));
        match (recording, clear) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Timers: clearing results from the screen, and while recording the level meter, the
    /// maximum duration and the stuck-key watchdog.
    fn tick(&mut self) {
        let now = Instant::now();
        if let Some((session, at)) = self.clear_at
            && now >= at
        {
            self.clear_at = None;
            self.dispatch(Event::DisplayElapsed { session });
        }

        let State::Recording {
            session,
            started_at,
            ..
        } = *self.machine.state()
        else {
            return;
        };
        let level = f32::from_bits(self.level.load(Ordering::Relaxed));
        let _ = self.app.emit_to(windows::OVERLAY, events::LEVEL, level);

        // Mute other sounds once it's clearly a dictation, so a quick tap or a quick Fn+⌫
        // doesn't interrupt the music. Not during meeting notes: the call would go quiet.
        if !self.quiet_checked && now.duration_since(started_at) >= MIN_RECORDING {
            self.quiet_checked = true;
            let meeting = self.app.state::<Meetings>().recording().is_some();
            if app_state::mute_while_dictating(&self.app) && !meeting {
                output::mute_others();
            }
        }

        let release = if now.duration_since(started_at) >= MAX_RECORDING {
            log::warn!("Recording reached the {MAX_RECORDING:?} limit; stopping");
            true
        } else if self
            .watchdog
            .as_mut()
            .is_some_and(|w| w.released(session, now))
        {
            log::warn!("Shortcut release event missing; stopping based on key state");
            true
        } else {
            false
        };
        if release {
            self.dispatch(Event::ShortcutReleased {
                session: Some(session),
                at: now,
            });
        }
    }

    fn dispatch(&mut self, event: Event) {
        let mut queue = VecDeque::from([event]);
        while let Some(event) = queue.pop_front() {
            log::debug!("Event: {}", event.name());
            let effects = self.machine.handle(event);
            // Effects first: on a press, the microphone starts before any UI work.
            for effect in effects {
                self.execute(effect, &mut queue);
            }
            self.publish();
        }
    }

    /// Sends the state to the UI when it changes, and shows or hides the indicator.
    fn publish(&mut self) {
        let can_retry = self.machine.can_retry();
        if can_retry != self.published_retry {
            self.published_retry = can_retry;
            log::info!(
                "Last recording {} retried",
                if can_retry {
                    "can be"
                } else {
                    "can no longer be"
                }
            );
            app_state::set_retry_available(&self.app, can_retry);
        }
        let view = StateView::from(self.machine.state());
        if view == self.published {
            return;
        }
        // The recording ended (or was cancelled): the sound comes back right away.
        if !matches!(view, StateView::Recording { .. }) {
            self.quiet_checked = false;
            output::unmute_others();
        }
        let was_visible = self.published != StateView::Idle;
        let visible = view != StateView::Idle;
        log::info!("Status: {}", describe(&view));
        self.published = view.clone();
        app_state::set_status(&self.app, view);
        match (was_visible, visible) {
            (false, true) => windows::show_overlay(&self.app),
            (true, false) => windows::hide_overlay(&self.app),
            _ => {}
        }
    }

    fn execute(&mut self, effect: Effect, queue: &mut VecDeque<Event>) {
        match effect {
            Effect::StartAudio { session } => self.start_audio(session, queue),
            Effect::WarmUpServer => {
                let server = app_state::server(&self.app);
                thread::spawn(move || transcribe::warm_up(&server));
            }
            Effect::FinishAudio { session } => {
                let event = match self.take_recorder(session).map(Recorder::stop) {
                    Some(Ok(clip)) => {
                        log::info!(
                            "Recording {session} finished ({:.1} s)",
                            clip.duration().as_secs_f32()
                        );
                        Event::AudioCaptured { session, clip }
                    }
                    Some(Err(message)) => Event::AudioFailed { session, message },
                    None => Event::AudioFailed {
                        session,
                        message: "The microphone wasn't recording".into(),
                    },
                };
                queue.push_back(event);
            }
            Effect::DiscardAudio { session } => {
                if let Some(recorder) = self.take_recorder(session) {
                    discard(recorder);
                }
            }
            Effect::Transcribe {
                session,
                language,
                clip,
            } => {
                let server = app_state::server(&self.app);
                let sender = self.sender.clone();
                thread::spawn(move || {
                    let result = guarded(|| transcribe::transcribe(&clip, language, &server));
                    let event = match result {
                        Ok(text) => Event::TranscriptReady { session, text },
                        // Hand the recording back, so "Retry Last Dictation" can send it again.
                        Err(message) => Event::TranscriptFailed {
                            session,
                            message,
                            clip: (!transcribe::is_silent(&clip)).then_some(clip),
                        },
                    };
                    let _ = sender.send(Message::Event(event));
                });
            }
            Effect::Remember { text, language } => {
                self.remembered = app_state::remember(&self.app, text, language);
            }
            Effect::Insert { session, text } => {
                let options = app_state::insert_options(&self.app);
                let remembered = self.remembered;
                let sender = self.sender.clone();
                thread::spawn(move || {
                    let result = guarded(|| insert::insert_text(&text, options));
                    match &result {
                        Ok(outcome) => log::info!("Dictation {session} inserted: {outcome:?}"),
                        Err(err) => log::warn!("Dictation {session} could not be inserted: {err}"),
                    }
                    // Only promise a backup that exists.
                    let result = result.map_err(|err| {
                        if remembered {
                            format!("{err}. The text is saved in Recent.")
                        } else {
                            err
                        }
                    });
                    let _ = sender.send(Message::Event(Event::InsertFinished { session, result }));
                });
            }
            Effect::ClearAfter { session, delay } => {
                self.clear_at = Some((session, Instant::now() + delay));
            }
        }
    }

    fn start_audio(&mut self, session: SessionId, queue: &mut VecDeque<Event>) {
        if let PermissionState::Denied | PermissionState::Restricted = permissions::microphone() {
            queue.push_back(Event::AudioFailed {
                session,
                message: "Microphone access is off. Allow it in Voca Settings → Permissions."
                    .into(),
            });
            return;
        }
        self.level.store(0, Ordering::Relaxed);
        let sender = self.sender.clone();
        let on_error: ErrorHandler = Arc::new(move |message| {
            let _ = sender.send(Message::Event(Event::AudioFailed { session, message }));
        });
        let pressed_at = match *self.machine.state() {
            State::Recording { started_at, .. } => started_at,
            _ => Instant::now(),
        };
        let choice = app_state::microphone(&self.app);
        let recorder = Recorder::start(choice, self.level.clone(), on_error, pressed_at);
        if let Some((_, previous)) = self.recorder.replace((session, recorder)) {
            discard(previous);
        }
        self.watchdog = watchdog::Watchdog::arm(&self.app, session);
    }

    fn take_recorder(&mut self, session: SessionId) -> Option<Recorder> {
        match self.recorder.take() {
            Some((owner, recorder)) if owner == session => Some(recorder),
            other => {
                self.recorder = other;
                None
            }
        }
    }
}

/// Stops a recording nobody needs, on another thread: the controller never waits for it.
fn discard(recorder: Recorder) {
    thread::spawn(move || {
        let _ = recorder.stop();
    });
}

/// Runs background work so that a crash (panic) inside it still ends with an error event:
/// otherwise the state machine would wait in "Transcribing…" or "Pasting…" forever.
fn guarded<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    panic::catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| {
        log::error!("Background work crashed");
        Err("Something went wrong inside Voca. Try again.".to_string())
    })
}

/// For logs: the phase, and how a dictation ended. Never includes dictated text.
fn describe(view: &StateView) -> String {
    match view {
        StateView::Idle => "idle".into(),
        StateView::Recording { language } => format!("recording ({})", language.code()),
        StateView::Finalizing { .. } => "finalizing".into(),
        StateView::Inserting => "inserting".into(),
        StateView::Finished { outcome } => format!("finished ({outcome:?})"),
        StateView::Error { message } => format!("error ({message})"),
    }
}

/// Stops a recording if the shortcut's modifier keys are no longer held but the release event
/// never arrived (it can get lost, e.g. when a password field turns on Secure Input).
mod watchdog {
    use std::time::Instant;

    use tauri::AppHandle;

    use crate::state::SessionId;

    #[cfg(target_os = "macos")]
    pub struct Watchdog {
        session: SessionId,
        modifiers: u64,
        up_since: Option<Instant>,
    }

    #[cfg(target_os = "macos")]
    impl Watchdog {
        /// Keys must be up this long before the shortcut counts as released.
        const GRACE: std::time::Duration = std::time::Duration::from_millis(300);

        pub fn arm(app: &AppHandle, session: SessionId) -> Option<Watchdog> {
            use crate::{app_state::AppState, macos::keyboard};
            use tauri::Manager;

            let active = &app.state::<AppState>().shortcut;
            let modifiers = if active.is_fn() {
                keyboard::FLAG_FN
            } else {
                keyboard::modifier_mask(active.get()?.mods)
            };
            // Only trust the key state if it shows the shortcut held right now, just after the
            // press. Otherwise (no modifiers, or the state isn't readable) stay out of the way.
            if !keyboard::modifiers_held(modifiers) {
                log::info!("Key-state watchdog not armed for recording {session}");
                return None;
            }
            Some(Watchdog {
                session,
                modifiers,
                up_since: None,
            })
        }

        pub fn released(&mut self, session: SessionId, now: Instant) -> bool {
            if session != self.session || crate::macos::keyboard::modifiers_held(self.modifiers) {
                self.up_since = None;
                return false;
            }
            now.duration_since(*self.up_since.get_or_insert(now)) >= Self::GRACE
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub struct Watchdog;

    #[cfg(not(target_os = "macos"))]
    impl Watchdog {
        pub fn arm(_app: &AppHandle, _session: SessionId) -> Option<Watchdog> {
            None
        }

        pub fn released(&mut self, _session: SessionId, _now: Instant) -> bool {
            false
        }
    }
}
