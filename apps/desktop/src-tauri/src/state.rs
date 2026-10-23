//! The dictation state machine.
//!
//! ```text
//!          press              release             text ready            pasted
//!   Idle ─────────▶ Recording ─────────▶ Finalizing ─────────▶ Inserting ─────────▶ Finished ─▶ Idle
//!    ▲                 │ tap / cancel         │ failure              │ failure    (shown briefly)
//!    └─────────────────┘                      └──────▶ Error ◀───────┘
//! ```
//!
//! [`Machine::handle`] is pure: it takes an [`Event`], moves to the next [`State`] and returns the
//! [`Effect`]s the controller has to carry out (start the microphone, paste text, ...). It never
//! touches hardware, so every rule below is covered by unit tests.
//!
//! Every recording gets a new session id. Events that belong to an older session — a late
//! transcript, a slow audio thread, a stale timer — no longer match and are ignored, which is
//! what makes duplicate and late events harmless.
//!
//! When transcription fails, the machine keeps the recording (in memory only) so it can be sent
//! again with [`Event::RetryRequested`], which goes from Idle, Finished or Error straight to
//! Finalizing with a new session. Only the latest recording can be retried: it is dropped once a
//! newer recording finishes, or when the retry gets it transcribed.

use std::time::{Duration, Instant};

use serde::Serialize;

use crate::{audio::AudioClip, settings::Language};

pub type SessionId = u64;

/// Shorter recordings are treated as accidental taps and thrown away.
pub const MIN_RECORDING: Duration = Duration::from_millis(300);
/// Holding Fn is also how Mac keyboards type some keys (Fn+← is Home, Fn+⌫ deletes forward). A
/// key pressed this soon after Fn means it was one of those, not the start of a dictation.
pub const COMBO_WINDOW: Duration = Duration::from_secs(1);
/// Recording stops on its own after this long, in case the key release is never seen.
pub const MAX_RECORDING: Duration = Duration::from_secs(5 * 60);
/// How long results stay on screen before Voca goes back to idle.
pub const PASTED_DISPLAY: Duration = Duration::from_millis(1200);
pub const NOTICE_DISPLAY: Duration = Duration::from_secs(3);
pub const ERROR_DISPLAY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Idle,
    Recording {
        session: SessionId,
        language: Language,
        started_at: Instant,
    },
    Finalizing {
        session: SessionId,
        language: Language,
    },
    Inserting {
        session: SessionId,
    },
    Finished {
        session: SessionId,
        outcome: Outcome,
    },
    Error {
        session: SessionId,
        message: String,
    },
}

/// How a successful dictation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Outcome {
    /// Pasted into the focused app.
    Pasted,
    /// Copied to the clipboard only, because auto-paste is turned off.
    Copied,
    /// Copied to the clipboard only, because Voca lacks the Accessibility permission.
    CopiedNeedsAccessibility,
    /// The recording had no speech in it.
    NothingHeard,
}

#[derive(Debug)]
pub enum Event {
    ShortcutPressed {
        language: Language,
        at: Instant,
    },
    /// `session` is `None` for the real key release. Synthetic releases (stuck-key watchdog,
    /// maximum duration) carry the session they were made for, so they can't stop a newer one.
    ShortcutReleased {
        session: Option<SessionId>,
        at: Instant,
    },
    CancelRequested,
    /// Another key was pressed while the shortcut key was held (Fn+⌫, say): it was a key
    /// combination, not a dictation. Only cancels a recording that started within
    /// [`COMBO_WINDOW`], so a stray key can't throw away a dictation in progress.
    ShortcutCombined {
        at: Instant,
    },
    AudioFailed {
        session: SessionId,
        message: String,
    },
    AudioCaptured {
        session: SessionId,
        clip: AudioClip,
    },
    TranscriptReady {
        session: SessionId,
        text: String,
    },
    TranscriptFailed {
        session: SessionId,
        message: String,
        /// The recording, handed back so it can be retried. `None` when retrying can't help
        /// (a silent recording).
        clip: Option<AudioClip>,
    },
    /// Send the last failed recording again ("Retry Last Dictation" in the menu).
    RetryRequested,
    /// The dictation language was changed (the language shortcut, Fn + the key under Esc, the
    /// menu). A recording in progress is transcribed in the new language.
    LanguageChanged {
        language: Language,
    },
    InsertFinished {
        session: SessionId,
        result: Result<Outcome, String>,
    },
    /// A result or error has been on screen long enough.
    DisplayElapsed {
        session: SessionId,
    },
}

impl Event {
    /// Name for logs. Deliberately excludes payloads, which can contain dictated text.
    pub fn name(&self) -> &'static str {
        match self {
            Event::ShortcutPressed { .. } => "ShortcutPressed",
            Event::ShortcutReleased { .. } => "ShortcutReleased",
            Event::CancelRequested => "CancelRequested",
            Event::ShortcutCombined { .. } => "ShortcutCombined",
            Event::AudioFailed { .. } => "AudioFailed",
            Event::AudioCaptured { .. } => "AudioCaptured",
            Event::TranscriptReady { .. } => "TranscriptReady",
            Event::TranscriptFailed { .. } => "TranscriptFailed",
            Event::RetryRequested => "RetryRequested",
            Event::LanguageChanged { .. } => "LanguageChanged",
            Event::InsertFinished { .. } => "InsertFinished",
            Event::DisplayElapsed { .. } => "DisplayElapsed",
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Effect {
    StartAudio {
        session: SessionId,
    },
    /// Get the Voca server (and its connection to Deepgram) ready while the user speaks, so the
    /// transcription doesn't have to wait for connections to open.
    WarmUpServer,
    /// Stop the microphone and deliver the recording as [`Event::AudioCaptured`].
    FinishAudio {
        session: SessionId,
    },
    /// Stop the microphone and throw the recording away.
    DiscardAudio {
        session: SessionId,
    },
    Transcribe {
        session: SessionId,
        language: Language,
        clip: AudioClip,
    },
    /// Save the text to recent dictations before pasting, so it survives a failed paste.
    Remember {
        text: String,
        language: Language,
    },
    Insert {
        session: SessionId,
        text: String,
    },
    /// Send [`Event::DisplayElapsed`] after `delay`.
    ClearAfter {
        session: SessionId,
        delay: Duration,
    },
}

#[derive(Debug)]
pub struct Machine {
    state: State,
    last_session: SessionId,
    /// The latest recording, if transcribing it failed.
    failed: Option<FailedRecording>,
}

#[derive(Debug)]
struct FailedRecording {
    clip: AudioClip,
    language: Language,
}

impl Default for Machine {
    fn default() -> Self {
        Machine {
            state: State::Idle,
            last_session: 0,
            failed: None,
        }
    }
}

impl Machine {
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Back to idle whatever is going on, after a crash while handling an event. Session numbers
    /// keep counting, so anything still in flight is ignored when it arrives.
    pub fn start_over(&mut self) {
        self.state = State::Idle;
    }

    /// Whether there is a failed recording that [`Event::RetryRequested`] would send again.
    pub fn can_retry(&self) -> bool {
        self.failed.is_some()
    }

    pub fn handle(&mut self, event: Event) -> Vec<Effect> {
        let current = std::mem::replace(&mut self.state, State::Idle);
        let (next, effects) = self.transition(current, event);
        self.state = next;
        effects
    }

    fn transition(&mut self, state: State, event: Event) -> (State, Vec<Effect>) {
        use Effect::*;

        match (state, event) {
            // Start recording from idle, or straight over a result that is still on screen.
            (
                State::Idle | State::Finished { .. } | State::Error { .. },
                Event::ShortcutPressed { language, at },
            ) => {
                self.last_session += 1;
                let session = self.last_session;
                (
                    State::Recording {
                        session,
                        language,
                        started_at: at,
                    },
                    // The microphone first: nothing may delay it.
                    vec![StartAudio { session }, WarmUpServer],
                )
            }

            (
                State::Recording {
                    session,
                    language,
                    started_at,
                },
                Event::ShortcutReleased {
                    session: target,
                    at,
                },
            ) if target.is_none_or(|target| target == session) => {
                if at.saturating_duration_since(started_at) < MIN_RECORDING {
                    (State::Idle, vec![DiscardAudio { session }])
                } else {
                    (
                        State::Finalizing { session, language },
                        vec![FinishAudio { session }],
                    )
                }
            }

            (State::Recording { session, .. }, Event::CancelRequested) => {
                (State::Idle, vec![DiscardAudio { session }])
            }
            (
                State::Recording {
                    session,
                    started_at,
                    ..
                },
                Event::ShortcutCombined { at },
            ) if at.saturating_duration_since(started_at) < COMBO_WINDOW => {
                (State::Idle, vec![DiscardAudio { session }])
            }
            // Whatever is still in flight for this session will be ignored when it arrives.
            (
                State::Finalizing { .. } | State::Finished { .. } | State::Error { .. },
                Event::CancelRequested,
            ) => (State::Idle, vec![]),

            (
                State::Recording { session, .. } | State::Finalizing { session, .. },
                Event::AudioFailed {
                    session: failed,
                    message,
                },
            ) if failed == session => (
                State::Error { session, message },
                vec![
                    DiscardAudio { session },
                    ClearAfter {
                        session,
                        delay: ERROR_DISPLAY,
                    },
                ],
            ),

            (
                State::Finalizing { session, language },
                Event::AudioCaptured {
                    session: captured,
                    clip,
                },
            ) if captured == session => {
                // A newer recording replaces the one that could be retried.
                self.failed = None;
                (
                    State::Finalizing { session, language },
                    vec![Transcribe {
                        session,
                        language,
                        clip,
                    }],
                )
            }

            (
                State::Finalizing { session, language },
                Event::TranscriptReady {
                    session: ready,
                    text,
                },
            ) if ready == session => {
                let text = text.trim();
                if text.is_empty() {
                    (
                        State::Finished {
                            session,
                            outcome: Outcome::NothingHeard,
                        },
                        vec![ClearAfter {
                            session,
                            delay: NOTICE_DISPLAY,
                        }],
                    )
                } else {
                    (
                        State::Inserting { session },
                        vec![
                            Remember {
                                text: text.to_string(),
                                language,
                            },
                            Insert {
                                session,
                                text: text.to_string(),
                            },
                        ],
                    )
                }
            }

            (
                State::Finalizing { session, language },
                Event::TranscriptFailed {
                    session: failed,
                    message,
                    clip,
                },
            ) if failed == session => {
                self.failed = clip.map(|clip| FailedRecording { clip, language });
                (
                    State::Error { session, message },
                    vec![ClearAfter {
                        session,
                        delay: ERROR_DISPLAY,
                    }],
                )
            }

            // Send the failed recording again, in the language it was recorded in. Ignored while
            // busy, and when there is nothing to retry.
            (
                state @ (State::Idle | State::Finished { .. } | State::Error { .. }),
                Event::RetryRequested,
            ) => match self.failed.take() {
                Some(FailedRecording { clip, language }) => {
                    self.last_session += 1;
                    let session = self.last_session;
                    (
                        State::Finalizing { session, language },
                        vec![Transcribe {
                            session,
                            language,
                            clip,
                        }],
                    )
                }
                None => (state, vec![]),
            },

            (
                State::Inserting { session },
                Event::InsertFinished {
                    session: finished,
                    result,
                },
            ) if finished == session => match result {
                Ok(outcome) => {
                    let delay = if outcome == Outcome::Pasted {
                        PASTED_DISPLAY
                    } else {
                        NOTICE_DISPLAY
                    };
                    (
                        State::Finished { session, outcome },
                        vec![ClearAfter { session, delay }],
                    )
                }
                Err(message) => (
                    State::Error {
                        session,
                        message: format!("Couldn't paste: {message}"),
                    },
                    vec![ClearAfter {
                        session,
                        delay: ERROR_DISPLAY,
                    }],
                ),
            },

            (
                State::Finished { session, .. } | State::Error { session, .. },
                Event::DisplayElapsed { session: elapsed },
            ) if elapsed == session => (State::Idle, vec![]),

            (
                State::Recording {
                    session,
                    started_at,
                    ..
                },
                Event::LanguageChanged { language },
            ) => (
                State::Recording {
                    session,
                    language,
                    started_at,
                },
                vec![],
            ),

            // Anything else is a duplicate or stale event (key repeat, a press while busy, a late
            // result from an abandoned session, ...) and is ignored.
            (state, event) => {
                // A press that does nothing is what "the shortcut stopped working" looks like:
                // the log says why.
                if matches!(event, Event::ShortcutPressed { .. }) {
                    log::info!("Shortcut pressed while {}: ignored", phase_name(&state));
                } else {
                    log::debug!("Ignored {} while {}", event.name(), phase_name(&state));
                }
                (state, vec![])
            }
        }
    }
}

fn phase_name(state: &State) -> &'static str {
    match state {
        State::Idle => "idle",
        State::Recording { .. } => "recording",
        State::Finalizing { .. } => "finalizing",
        State::Inserting { .. } => "inserting",
        State::Finished { .. } => "finished",
        State::Error { .. } => "error",
    }
}

/// What the UI needs to know about the current state.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "phase",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum StateView {
    Idle,
    Recording { language: Language },
    Finalizing { language: Language },
    Inserting,
    Finished { outcome: Outcome },
    Error { message: String },
}

impl From<&State> for StateView {
    fn from(state: &State) -> Self {
        match state {
            State::Idle => StateView::Idle,
            State::Recording { language, .. } => StateView::Recording {
                language: *language,
            },
            State::Finalizing { language, .. } => StateView::Finalizing {
                language: *language,
            },
            State::Inserting { .. } => StateView::Inserting,
            State::Finished { outcome, .. } => StateView::Finished { outcome: *outcome },
            State::Error { message, .. } => StateView::Error {
                message: message.clone(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EN: Language = Language::En;

    fn clip() -> AudioClip {
        AudioClip {
            samples: vec![0.1; 16_000],
            sample_rate: 16_000,
        }
    }

    /// A machine that has just started recording session 1 at `t0`.
    fn recording(t0: Instant) -> Machine {
        let mut machine = Machine::default();
        machine.handle(Event::ShortcutPressed {
            language: EN,
            at: t0,
        });
        machine
    }

    /// A machine in `Finalizing` for session 1, with the audio already handed to transcription.
    fn finalizing(t0: Instant) -> Machine {
        let mut machine = recording(t0);
        machine.handle(Event::ShortcutReleased {
            session: None,
            at: t0 + Duration::from_secs(2),
        });
        machine.handle(Event::AudioCaptured {
            session: 1,
            clip: clip(),
        });
        machine
    }

    #[test]
    fn press_starts_recording() {
        let t0 = Instant::now();
        let mut machine = Machine::default();
        let effects = machine.handle(Event::ShortcutPressed {
            language: Language::Cs,
            at: t0,
        });
        assert_eq!(
            effects,
            vec![Effect::StartAudio { session: 1 }, Effect::WarmUpServer]
        );
        assert_eq!(
            machine.state(),
            &State::Recording {
                session: 1,
                language: Language::Cs,
                started_at: t0
            }
        );
    }

    #[test]
    fn full_dictation_round_trip() {
        let t0 = Instant::now();
        let mut machine = recording(t0);

        let effects = machine.handle(Event::ShortcutReleased {
            session: None,
            at: t0 + Duration::from_secs(2),
        });
        assert_eq!(effects, vec![Effect::FinishAudio { session: 1 }]);
        assert_eq!(
            machine.state(),
            &State::Finalizing {
                session: 1,
                language: EN
            }
        );

        let effects = machine.handle(Event::AudioCaptured {
            session: 1,
            clip: clip(),
        });
        assert_eq!(
            effects,
            vec![Effect::Transcribe {
                session: 1,
                language: EN,
                clip: clip()
            }]
        );

        let effects = machine.handle(Event::TranscriptReady {
            session: 1,
            text: "  Hello world. ".into(),
        });
        assert_eq!(
            effects,
            vec![
                Effect::Remember {
                    text: "Hello world.".into(),
                    language: EN
                },
                Effect::Insert {
                    session: 1,
                    text: "Hello world.".into()
                },
            ]
        );
        assert_eq!(machine.state(), &State::Inserting { session: 1 });

        let effects = machine.handle(Event::InsertFinished {
            session: 1,
            result: Ok(Outcome::Pasted),
        });
        assert_eq!(
            effects,
            vec![Effect::ClearAfter {
                session: 1,
                delay: PASTED_DISPLAY
            }]
        );
        assert_eq!(
            machine.state(),
            &State::Finished {
                session: 1,
                outcome: Outcome::Pasted
            }
        );

        assert!(
            machine
                .handle(Event::DisplayElapsed { session: 1 })
                .is_empty()
        );
        assert_eq!(machine.state(), &State::Idle);
    }

    #[test]
    fn quick_tap_is_discarded() {
        let t0 = Instant::now();
        let mut machine = recording(t0);
        let effects = machine.handle(Event::ShortcutReleased {
            session: None,
            at: t0 + Duration::from_millis(100),
        });
        assert_eq!(effects, vec![Effect::DiscardAudio { session: 1 }]);
        assert_eq!(machine.state(), &State::Idle);
    }

    #[test]
    fn duplicate_presses_and_stray_releases_are_ignored() {
        let t0 = Instant::now();
        let mut machine = recording(t0);
        let before = machine.state().clone();
        assert!(
            machine
                .handle(Event::ShortcutPressed {
                    language: EN,
                    at: t0
                })
                .is_empty()
        );
        assert_eq!(machine.state(), &before);

        let mut idle = Machine::default();
        assert!(
            idle.handle(Event::ShortcutReleased {
                session: None,
                at: t0
            })
            .is_empty()
        );
        assert_eq!(idle.state(), &State::Idle);
    }

    #[test]
    fn starting_over_lets_the_next_press_work() {
        let t0 = Instant::now();
        let mut machine = finalizing(t0);
        machine.start_over();
        assert_eq!(machine.state(), &State::Idle);
        let effects = machine.handle(Event::ShortcutPressed {
            language: EN,
            at: t0,
        });
        assert_eq!(effects[0], Effect::StartAudio { session: 2 });
        // The old session's transcript arrives late: ignored.
        assert!(
            machine
                .handle(Event::TranscriptReady {
                    session: 1,
                    text: "old".into(),
                })
                .is_empty()
        );
        assert!(matches!(
            machine.state(),
            State::Recording { session: 2, .. }
        ));
    }

    #[test]
    fn presses_while_busy_are_ignored() {
        let t0 = Instant::now();
        let mut machine = finalizing(t0);
        assert!(
            machine
                .handle(Event::ShortcutPressed {
                    language: EN,
                    at: t0
                })
                .is_empty()
        );
        machine.handle(Event::TranscriptReady {
            session: 1,
            text: "hi".into(),
        });
        assert!(
            machine
                .handle(Event::ShortcutPressed {
                    language: EN,
                    at: t0
                })
                .is_empty()
        );
        assert_eq!(machine.state(), &State::Inserting { session: 1 });
    }

    #[test]
    fn synthetic_release_only_stops_its_own_session() {
        let t0 = Instant::now();
        let later = t0 + Duration::from_secs(1);
        let mut machine = recording(t0);
        machine.handle(Event::CancelRequested);
        machine.handle(Event::ShortcutPressed {
            language: EN,
            at: t0,
        });

        // A stale watchdog release for session 1 must not stop session 2.
        assert!(
            machine
                .handle(Event::ShortcutReleased {
                    session: Some(1),
                    at: later
                })
                .is_empty()
        );
        assert!(matches!(
            machine.state(),
            State::Recording { session: 2, .. }
        ));

        let effects = machine.handle(Event::ShortcutReleased {
            session: Some(2),
            at: later,
        });
        assert_eq!(effects, vec![Effect::FinishAudio { session: 2 }]);
    }

    #[test]
    fn late_events_from_an_abandoned_session_are_ignored() {
        let t0 = Instant::now();
        let mut machine = finalizing(t0);
        machine.handle(Event::CancelRequested);
        machine.handle(Event::ShortcutPressed {
            language: EN,
            at: t0,
        });

        assert!(
            machine
                .handle(Event::AudioCaptured {
                    session: 1,
                    clip: clip()
                })
                .is_empty()
        );
        assert!(
            machine
                .handle(Event::TranscriptReady {
                    session: 1,
                    text: "old".into()
                })
                .is_empty()
        );
        assert!(
            machine
                .handle(Event::DisplayElapsed { session: 1 })
                .is_empty()
        );
        assert!(matches!(
            machine.state(),
            State::Recording { session: 2, .. }
        ));
    }

    #[test]
    fn empty_transcript_means_nothing_heard() {
        let t0 = Instant::now();
        let mut machine = finalizing(t0);
        let effects = machine.handle(Event::TranscriptReady {
            session: 1,
            text: "   ".into(),
        });
        assert_eq!(
            effects,
            vec![Effect::ClearAfter {
                session: 1,
                delay: NOTICE_DISPLAY
            }]
        );
        assert_eq!(
            machine.state(),
            &State::Finished {
                session: 1,
                outcome: Outcome::NothingHeard
            }
        );
    }

    #[test]
    fn microphone_failure_shows_an_error_and_a_new_press_recovers() {
        let t0 = Instant::now();
        let mut machine = recording(t0);
        let effects = machine.handle(Event::AudioFailed {
            session: 1,
            message: "Microphone unplugged".into(),
        });
        assert_eq!(
            effects,
            vec![
                Effect::DiscardAudio { session: 1 },
                Effect::ClearAfter {
                    session: 1,
                    delay: ERROR_DISPLAY
                },
            ]
        );
        assert_eq!(
            machine.state(),
            &State::Error {
                session: 1,
                message: "Microphone unplugged".into()
            }
        );

        let effects = machine.handle(Event::ShortcutPressed {
            language: EN,
            at: t0,
        });
        assert_eq!(
            effects,
            vec![Effect::StartAudio { session: 2 }, Effect::WarmUpServer]
        );
    }

    #[test]
    fn transcription_failure_shows_an_error() {
        let t0 = Instant::now();
        let mut machine = finalizing(t0);
        machine.handle(Event::TranscriptFailed {
            session: 1,
            message: "Network is down".into(),
            clip: Some(clip()),
        });
        assert_eq!(
            machine.state(),
            &State::Error {
                session: 1,
                message: "Network is down".into()
            }
        );
        assert!(machine.can_retry());
    }

    /// A machine whose session-1 recording (in Czech) failed to transcribe.
    fn failed(t0: Instant) -> Machine {
        let mut machine = Machine::default();
        machine.handle(Event::ShortcutPressed {
            language: Language::Cs,
            at: t0,
        });
        machine.handle(Event::ShortcutReleased {
            session: None,
            at: t0 + Duration::from_secs(2),
        });
        machine.handle(Event::AudioCaptured {
            session: 1,
            clip: clip(),
        });
        machine.handle(Event::TranscriptFailed {
            session: 1,
            message: "Can't reach the Voca server.".into(),
            clip: Some(clip()),
        });
        machine
    }

    #[test]
    fn retry_sends_the_failed_recording_again() {
        let mut machine = failed(Instant::now());
        // Straight from the error on screen: a new session, in the recording's own language.
        let effects = machine.handle(Event::RetryRequested);
        assert_eq!(
            effects,
            vec![Effect::Transcribe {
                session: 2,
                language: Language::Cs,
                clip: clip()
            }]
        );
        assert_eq!(
            machine.state(),
            &State::Finalizing {
                session: 2,
                language: Language::Cs
            }
        );
        assert!(!machine.can_retry());

        // Success continues like any dictation.
        let effects = machine.handle(Event::TranscriptReady {
            session: 2,
            text: "Dobrý den.".into(),
        });
        assert!(matches!(
            effects[..],
            [Effect::Remember { .. }, Effect::Insert { session: 2, .. }]
        ));
    }

    #[test]
    fn retry_works_after_the_error_is_gone() {
        let mut machine = failed(Instant::now());
        machine.handle(Event::DisplayElapsed { session: 1 });
        assert_eq!(machine.state(), &State::Idle);
        assert_eq!(machine.handle(Event::RetryRequested).len(), 1);
    }

    #[test]
    fn a_retry_that_fails_again_can_be_retried() {
        let mut machine = failed(Instant::now());
        machine.handle(Event::RetryRequested);
        machine.handle(Event::TranscriptFailed {
            session: 2,
            message: "Still down.".into(),
            clip: Some(clip()),
        });
        assert!(machine.can_retry());
        assert!(matches!(
            machine.handle(Event::RetryRequested)[..],
            [Effect::Transcribe { session: 3, .. }]
        ));
    }

    #[test]
    fn nothing_to_retry_is_ignored() {
        let mut machine = Machine::default();
        assert!(machine.handle(Event::RetryRequested).is_empty());
        assert_eq!(machine.state(), &State::Idle);

        // A silent recording isn't kept: retrying it can't help.
        let mut machine = finalizing(Instant::now());
        machine.handle(Event::TranscriptFailed {
            session: 1,
            message: "No sound from the mic.".into(),
            clip: None,
        });
        assert!(!machine.can_retry());
        assert!(machine.handle(Event::RetryRequested).is_empty());
    }

    #[test]
    fn retry_is_ignored_while_busy_and_kept_for_later() {
        let t0 = Instant::now();
        let mut machine = failed(t0);
        machine.handle(Event::ShortcutPressed {
            language: EN,
            at: t0,
        });
        assert!(machine.handle(Event::RetryRequested).is_empty());
        assert!(matches!(
            machine.state(),
            State::Recording { session: 2, .. }
        ));
        // An accidental tap doesn't throw the failed recording away.
        machine.handle(Event::ShortcutReleased {
            session: None,
            at: t0 + Duration::from_millis(50),
        });
        assert!(machine.can_retry());
    }

    #[test]
    fn a_newer_recording_replaces_the_failed_one() {
        let t0 = Instant::now();
        let mut machine = failed(t0);
        machine.handle(Event::ShortcutPressed {
            language: EN,
            at: t0,
        });
        machine.handle(Event::ShortcutReleased {
            session: None,
            at: t0 + Duration::from_secs(2),
        });
        machine.handle(Event::AudioCaptured {
            session: 2,
            clip: clip(),
        });
        assert!(!machine.can_retry());
    }

    #[test]
    fn a_late_failure_from_an_old_session_is_not_kept() {
        let t0 = Instant::now();
        let mut machine = finalizing(t0);
        machine.handle(Event::CancelRequested);
        machine.handle(Event::TranscriptFailed {
            session: 1,
            message: "Too late.".into(),
            clip: Some(clip()),
        });
        assert!(!machine.can_retry());
    }

    #[test]
    fn paste_failure_shows_an_error() {
        let t0 = Instant::now();
        let mut machine = finalizing(t0);
        machine.handle(Event::TranscriptReady {
            session: 1,
            text: "hi".into(),
        });
        machine.handle(Event::InsertFinished {
            session: 1,
            result: Err("no focus".into()),
        });
        match machine.state() {
            State::Error { message, .. } => assert_eq!(message, "Couldn't paste: no focus"),
            other => panic!("expected error state, got {other:?}"),
        }
    }

    #[test]
    fn copy_only_outcomes_stay_on_screen_longer() {
        let t0 = Instant::now();
        let mut machine = finalizing(t0);
        machine.handle(Event::TranscriptReady {
            session: 1,
            text: "hi".into(),
        });
        let effects = machine.handle(Event::InsertFinished {
            session: 1,
            result: Ok(Outcome::CopiedNeedsAccessibility),
        });
        assert_eq!(
            effects,
            vec![Effect::ClearAfter {
                session: 1,
                delay: NOTICE_DISPLAY
            }]
        );
    }

    #[test]
    fn a_language_change_while_recording_applies_to_that_recording() {
        let t0 = Instant::now();
        let mut machine = recording(t0);
        let effects = machine.handle(Event::LanguageChanged {
            language: Language::Cs,
        });
        assert!(effects.is_empty());
        assert_eq!(
            StateView::from(machine.state()),
            StateView::Recording {
                language: Language::Cs
            }
        );
        machine.handle(Event::ShortcutReleased {
            session: None,
            at: t0 + Duration::from_secs(2),
        });
        let effects = machine.handle(Event::AudioCaptured {
            session: 1,
            clip: clip(),
        });
        assert_eq!(
            effects,
            vec![Effect::Transcribe {
                session: 1,
                language: Language::Cs,
                clip: clip(),
            }]
        );
    }

    #[test]
    fn a_language_change_after_recording_is_for_the_next_dictation() {
        let t0 = Instant::now();
        let mut machine = finalizing(t0);
        machine.handle(Event::LanguageChanged {
            language: Language::Cs,
        });
        assert_eq!(
            machine.state(),
            &State::Finalizing {
                session: 1,
                language: EN
            }
        );
        let mut idle = Machine::default();
        assert!(
            idle.handle(Event::LanguageChanged {
                language: Language::Cs
            })
            .is_empty()
        );
        assert_eq!(idle.state(), &State::Idle);
    }

    #[test]
    fn a_key_combination_right_after_the_press_is_not_a_dictation() {
        let t0 = Instant::now();
        let mut machine = recording(t0);
        let effects = machine.handle(Event::ShortcutCombined {
            at: t0 + Duration::from_millis(200),
        });
        assert_eq!(effects, vec![Effect::DiscardAudio { session: 1 }]);
        assert_eq!(machine.state(), &State::Idle);
    }

    #[test]
    fn a_stray_key_during_a_dictation_doesnt_throw_it_away() {
        let t0 = Instant::now();
        let mut machine = recording(t0);
        let effects = machine.handle(Event::ShortcutCombined {
            at: t0 + COMBO_WINDOW + Duration::from_millis(1),
        });
        assert!(effects.is_empty());
        assert!(matches!(machine.state(), State::Recording { .. }));

        // And a combination never touches a dictation that is already being transcribed.
        let mut machine = finalizing(t0);
        assert!(
            machine
                .handle(Event::ShortcutCombined { at: t0 })
                .is_empty()
        );
        assert!(matches!(machine.state(), State::Finalizing { .. }));
    }

    #[test]
    fn cancel_while_recording_discards_audio() {
        let t0 = Instant::now();
        let mut machine = recording(t0);
        assert_eq!(
            machine.handle(Event::CancelRequested),
            vec![Effect::DiscardAudio { session: 1 }]
        );
        assert_eq!(machine.state(), &State::Idle);
    }

    #[test]
    fn stale_display_timer_does_not_clear_a_newer_result() {
        let t0 = Instant::now();
        let mut machine = recording(t0);
        machine.handle(Event::AudioFailed {
            session: 1,
            message: "first".into(),
        });
        machine.handle(Event::ShortcutPressed {
            language: EN,
            at: t0,
        });
        machine.handle(Event::AudioFailed {
            session: 2,
            message: "second".into(),
        });

        assert!(
            machine
                .handle(Event::DisplayElapsed { session: 1 })
                .is_empty()
        );
        assert_eq!(
            machine.state(),
            &State::Error {
                session: 2,
                message: "second".into()
            }
        );
    }

    #[test]
    fn state_view_serializes_for_the_ui() {
        let view = StateView::Recording {
            language: Language::Cs,
        };
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            serde_json::json!({ "phase": "recording", "language": "cs" })
        );
        let view = StateView::Finished {
            outcome: Outcome::CopiedNeedsAccessibility,
        };
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            serde_json::json!({ "phase": "finished", "outcome": "copiedNeedsAccessibility" })
        );
    }
}
