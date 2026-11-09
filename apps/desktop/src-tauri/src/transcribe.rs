//! Turns a recording into text by sending it to the Voca server (`services/api`).
//!
//! The recording is downsampled to 16 kHz, encoded as WAV and uploaded with the person's access
//! token. A failed connection, or a server answer marked "retryable", is retried once (the
//! audio is still in memory). Nothing else is retried: after a timeout or a dropped answer the
//! server may already have transcribed (and billed) the recording. Every failure comes back as a
//! message for the person dictating.
//!
//! Meeting recordings (see `meetings`) go the same way, as FLAC from a file on disk.

use std::{
    fs::{self, File},
    path::Path,
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

use bytes::Bytes;
use reqwest::{
    StatusCode,
    blocking::{Client, Response},
    header::CONTENT_TYPE,
};
use serde::{Deserialize, Serialize};

use crate::{
    audio::AudioClip,
    meetings::Segment,
    settings::{self, Language},
    wav,
};

/// Recordings quieter than this are treated as silence and never uploaded. Even a quiet room is
/// louder than this, so it means the microphone delivered nothing: usually a missing permission
/// (macOS then delivers silence instead of an error) or a muted input.
pub const SILENCE_DBFS: f32 = -60.0;
// Messages show in the dictation pill, which fits about 85 characters.
const SILENCE_MESSAGE: &str =
    "No sound from the mic. Check Voca's microphone permission and the input volume.";
const RETRY_DELAY: Duration = Duration::from_millis(600);
const WARM_UP_TIMEOUT: Duration = Duration::from_secs(5);

/// Where to send recordings, and the person's access token.
#[derive(Debug, Clone)]
pub struct Server {
    pub url: String,
    pub token: Option<String>,
}

/// The account behind an access token, as reported by the server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub user: String,
    pub minutes_used_today: f64,
    pub daily_limit_minutes: f64,
}

/// Whether a recording is silent, so uploading (or retrying) it can't help.
pub fn is_silent(clip: &AudioClip) -> bool {
    clip.peak_dbfs() < SILENCE_DBFS
}

pub fn transcribe(clip: &AudioClip, language: Language, server: &Server) -> Result<String, String> {
    if is_silent(clip) {
        log::info!("Recording is silent; not uploading");
        return Err(SILENCE_MESSAGE.to_string());
    }
    let token = token(server)?;
    settings::validate_server_url(&server.url)?;
    let samples = wav::resample(&clip.samples, clip.sample_rate, wav::UPLOAD_RATE);
    // `Bytes` is shared, so a retry doesn't copy the recording.
    let audio = Bytes::from(wav::encode(&samples, wav::UPLOAD_RATE));
    let url = format!(
        "{}/v1/transcriptions?language={}",
        server.url,
        language.code()
    );

    let started = Instant::now();
    let result = with_one_retry(|| {
        let response = client()?
            .post(&url)
            .bearer_auth(token)
            .header(CONTENT_TYPE, "audio/wav")
            .timeout(upload_timeout(audio.len()))
            .body(audio.clone())
            .send()
            .map_err(|err| network_failure(&err, &server.url))?;
        read_json::<Transcription>(response)
    });
    match &result {
        Ok(_) => log::info!(
            "Transcribed {:.1} s ({} KB) in {} ms",
            clip.duration().as_secs_f32(),
            audio.len() / 1024,
            started.elapsed().as_millis()
        ),
        Err(message) => log::warn!("Transcription failed: {message}"),
    }
    result.map(|transcription| transcription.text)
}

/// A meeting as the server transcribed it.
#[derive(Debug, PartialEq)]
pub struct MeetingResult {
    pub segments: Vec<Segment>,
    /// What transcribing it cost (an estimate from the server; none from older servers).
    pub cost_usd: Option<f64>,
}

/// Sends a meeting recording (FLAC, see `meetings::flac`) to the server, which answers with who
/// said what. Like dictation, only a failed connection is retried.
pub fn transcribe_meeting(
    audio: &Path,
    language: Language,
    server: &Server,
) -> Result<MeetingResult, String> {
    let token = token(server)?;
    settings::validate_server_url(&server.url)?;
    let size = fs::metadata(audio)
        .map_err(|err| format!("Couldn't read the recording: {err}"))?
        .len();
    // Check the server and the token first. A recording sent from a file can't tell "the server
    // isn't running" from "the connection dropped", and a wrong token would only show up after
    // sending the whole meeting.
    check_connection(server)?;
    let url = format!("{}/v1/meetings?language={}", server.url, language.code());

    let started = Instant::now();
    let result = with_one_retry(|| {
        let file = File::open(audio)
            .map_err(|err| Failure::fatal(format!("Couldn't read the recording: {err}")))?;
        let response = client()?
            .post(&url)
            .bearer_auth(token)
            .header(CONTENT_TYPE, "audio/flac")
            .timeout(meeting_timeout(size))
            .body(file)
            .send()
            .map_err(|err| network_failure(&err, &server.url))?;
        read_json::<MeetingTranscription>(response)
    });
    match &result {
        Ok(transcription) => log::info!(
            "Transcribed a {:.1}-minute meeting ({} MB) in {} s",
            transcription.duration_seconds / 60.0,
            size / 1_000_000,
            started.elapsed().as_secs()
        ),
        Err(message) => log::warn!("Meeting transcription failed: {message}"),
    }
    result.map(|transcription| MeetingResult {
        segments: transcription.segments,
        cost_usd: transcription.cost_usd,
    })
}

/// Tells the server that a recording is on its way, so it can open its connection to Deepgram
/// while the user is still speaking. This also opens (and keeps) this app's connection to the
/// server. Best effort: failures are only logged, and the transcription reports real problems.
pub fn warm_up(server: &Server) {
    let Some(token) = server.token.as_deref() else {
        return;
    };
    if settings::validate_server_url(&server.url).is_err() {
        return;
    }
    let result = client()
        .map_err(|failure| failure.message)
        .and_then(|client| {
            client
                .post(format!("{}/v1/warmup", server.url))
                .bearer_auth(token)
                .timeout(WARM_UP_TIMEOUT)
                .send()
                .map_err(|err| err.to_string())
        });
    match result {
        Ok(response) if response.status().is_success() => log::debug!("Server warmed up"),
        // An older server without /v1/warmup answers 404, which is fine.
        Ok(response) => log::debug!("Server warmup answered {}", response.status()),
        Err(err) => log::debug!("Server warmup failed: {err}"),
    }
}

/// Checks the server address and token, for the "Test connection" button.
pub fn check_connection(server: &Server) -> Result<Account, String> {
    let token = token(server)?;
    settings::validate_server_url(&server.url)?;
    let response = client()
        .map_err(|failure| failure.message)?
        .get(format!("{}/v1/me", server.url))
        .bearer_auth(token)
        .send()
        .map_err(|err| network_failure(&err, &server.url).message)?;
    read_json(response).map_err(|failure| failure.message)
}

fn token(server: &Server) -> Result<&str, String> {
    server
        .token
        .as_deref()
        .ok_or_else(|| "Add your access token in Voca Settings → Transcription.".to_string())
}

/// Time allowed for an upload and its answer: 90 s for the server and Deepgram, plus time to
/// send the recording at a slow ~0.5 Mbit/s, so long dictations work on a weak connection
/// (a 5-minute recording gets about 4.5 minutes).
fn upload_timeout(bytes: usize) -> Duration {
    Duration::from_secs(90 + (bytes / 64_000) as u64)
}

/// Time allowed for a meeting upload and its answer: the server allows the speech service 15
/// minutes, plus time to send the recording at a slow ~0.5 Mbit/s.
fn meeting_timeout(bytes: u64) -> Duration {
    Duration::from_secs(16 * 60 + bytes / 64_000)
}

/// One HTTP client for the app's lifetime, so connections (and TLS sessions) are reused.
fn client() -> Result<&'static Client, Failure> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(90))
                // Ignore HTTP_PROXY and friends: a proxy would see the token of a plain
                // http://localhost connection, which is only allowed because it stays on this Mac.
                .no_proxy()
                .build()
                .map_err(|err| format!("Couldn't set up networking ({err}). Restart Voca."))
        })
        .as_ref()
        .map_err(|message| Failure::fatal(message.clone()))
}

#[derive(Deserialize)]
struct Transcription {
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MeetingTranscription {
    segments: Vec<Segment>,
    duration_seconds: f64,
    #[serde(default)]
    cost_usd: Option<f64>,
}

/// The server's error body: `{"error": {"code", "message", "retryable"}}`.
#[derive(Deserialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Deserialize)]
struct ErrorDetail {
    message: String,
    #[serde(default)]
    retryable: bool,
}

#[derive(Debug)]
struct Failure {
    message: String,
    retryable: bool,
}

impl Failure {
    fn fatal(message: impl Into<String>) -> Self {
        Failure {
            message: message.into(),
            retryable: false,
        }
    }

    fn retryable(message: impl Into<String>) -> Self {
        Failure {
            message: message.into(),
            retryable: true,
        }
    }
}

fn with_one_retry<T>(mut attempt: impl FnMut() -> Result<T, Failure>) -> Result<T, String> {
    match attempt() {
        Err(failure) if failure.retryable => {
            log::info!("Retrying after: {}", failure.message);
            thread::sleep(RETRY_DELAY);
            attempt().map_err(|failure| failure.message)
        }
        other => other.map_err(|failure| failure.message),
    }
}

/// Only a failed connection is retried: the request never reached the server. After a timeout
/// or another failure the server may be transcribing it already.
fn network_failure(err: &reqwest::Error, server_url: &str) -> Failure {
    if is_tls_failure(err) {
        // Also a connection error, but retrying won't help, and "is it running?" would mislead.
        log::warn!("Secure connection to the Voca server failed: {err:?}");
        Failure::fatal(format!(
            "Couldn't connect securely to {server_url}. Check the server's HTTPS certificate."
        ))
    } else if err.is_connect() {
        Failure::retryable(format!(
            "Can't reach the Voca server at {server_url}. Is it running?"
        ))
    } else if err.is_timeout() {
        Failure::fatal("The Voca server took too long to answer. Try again.")
    } else {
        log::warn!("Request to the Voca server failed: {err}");
        Failure::fatal("Lost the connection to the Voca server. Try again.")
    }
}

/// Whether the HTTPS handshake failed (an untrusted or expired certificate, or a server that
/// doesn't speak HTTPS).
fn is_tls_failure(err: &reqwest::Error) -> bool {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(error) = cause {
        if error.is::<native_tls::Error>() {
            return true;
        }
        cause = error.source();
    }
    false
}

fn read_json<T: for<'de> Deserialize<'de>>(response: Response) -> Result<T, Failure> {
    let status = response.status();
    let body = response
        .bytes()
        .map_err(|_| Failure::fatal("The connection to the Voca server dropped. Try again."))?;
    if status.is_success() {
        return serde_json::from_slice(&body).map_err(|_| {
            Failure::fatal(
                "The Voca server sent an unexpected answer. Check the address in Settings.",
            )
        });
    }
    if let Ok(ErrorBody { error }) = serde_json::from_slice::<ErrorBody>(&body) {
        return Err(Failure {
            message: error.message,
            retryable: error.retryable,
        });
    }
    // Not a Voca server error (wrong address, proxy, crash): explain by status.
    Err(match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            Failure::fatal("The server didn't accept your access token. Check it in Voca Settings.")
        }
        StatusCode::NOT_FOUND => Failure::fatal(
            "That address doesn't look like a Voca server. Check the server address in Settings.",
        ),
        // Not retried: some hosting proxies answer 502/503 while the server is still working
        // on the request, and a retry would transcribe (and bill) it twice.
        status if status.is_server_error() => Failure::fatal(format!(
            "The Voca server had a problem ({status}). Try again."
        )),
        status => Failure::fatal(format!(
            "The Voca server refused the request ({status}). Check the address in Settings."
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        sync::mpsc,
    };

    /// A tiny HTTP server answering each connection with the next canned response. Sends back
    /// what it received: (request line + headers, body).
    fn stub_server(
        responses: Vec<(u16, &'static str)>,
    ) -> (String, mpsc::Receiver<(String, Vec<u8>)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sender, received) = mpsc::channel();
        thread::spawn(move || {
            for (status, body) in responses {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let mut head = String::new();
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    if line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                let mut request_body = vec![0; length];
                reader.read_exact(&mut request_body).unwrap();
                sender.send((head, request_body)).unwrap();
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                reader.get_mut().write_all(reply.as_bytes()).unwrap();
            }
        });
        (url, received)
    }

    fn speech() -> AudioClip {
        let samples = (0..48_000).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        AudioClip {
            samples,
            sample_rate: 48_000,
        }
    }

    fn server(url: String) -> Server {
        Server {
            url,
            token: Some("voca_test".into()),
        }
    }

    #[test]
    fn uploads_16_khz_wav_with_the_token_and_language() {
        let (url, received) = stub_server(vec![(
            200,
            r#"{"text":"Dobrý den.","language":"cs","durationSeconds":1.0}"#,
        )]);
        let text = transcribe(&speech(), Language::Cs, &server(url)).unwrap();
        assert_eq!(text, "Dobrý den.");

        let (head, body) = received.recv().unwrap();
        assert!(head.starts_with("POST /v1/transcriptions?language=cs HTTP/1.1"));
        let head = head.to_lowercase();
        assert!(head.contains("authorization: bearer voca_test"));
        assert!(head.contains("content-type: audio/wav"));
        assert_eq!(&body[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(body[24..28].try_into().unwrap()), 16_000);
        assert_eq!(body.len(), 44 + 16_000 * 2);
    }

    #[test]
    fn uploads_meetings_as_flac_and_reads_the_segments() {
        let (url, received) = stub_server(vec![
            (
                200,
                r#"{"user":"roman","minutesUsedToday":1.0,"dailyLimitMinutes":60.0}"#,
            ),
            (
                200,
                r#"{"segments":[{"start":0.5,"end":2.0,"channel":0,"speaker":1,"text":"Ahoj."}],
                    "language":"cs","durationSeconds":61.0,"costUsd":0.0044}"#,
            ),
        ]);
        let dir = std::env::temp_dir().join(format!("voca-meeting-upload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("upload.flac");
        std::fs::write(&audio, b"fLaC and the rest").unwrap();

        let result = transcribe_meeting(&audio, Language::Cs, &server(url)).unwrap();
        assert_eq!(
            result.segments,
            vec![Segment {
                start: 0.5,
                end: 2.0,
                channel: 0,
                speaker: 1,
                text: "Ahoj.".into()
            }]
        );
        assert_eq!(result.cost_usd, Some(0.0044));
        let (head, _) = received.recv().unwrap();
        assert!(head.starts_with("GET /v1/me HTTP/1.1"));
        let (head, body) = received.recv().unwrap();
        assert!(head.starts_with("POST /v1/meetings?language=cs HTTP/1.1"));
        let head = head.to_lowercase();
        assert!(head.contains("authorization: bearer voca_test"));
        assert!(head.contains("content-type: audio/flac"));
        assert_eq!(body, b"fLaC and the rest");
    }

    #[test]
    fn explains_when_the_server_is_not_running_for_a_meeting() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}");
        let dir = std::env::temp_dir().join(format!("voca-meeting-offline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("upload.flac");
        std::fs::write(&audio, vec![0_u8; 100_000]).unwrap();
        let error = transcribe_meeting(&audio, Language::En, &server(url.clone())).unwrap_err();
        assert_eq!(
            error,
            format!("Can't reach the Voca server at {url}. Is it running?")
        );
    }

    #[test]
    fn meetings_are_not_sent_with_a_rejected_token() {
        let (url, received) = stub_server(vec![(
            401,
            r#"{"error":{"code":"unauthorized","message":"The server didn't accept this access token. Check it in Voca Settings.","retryable":false}}"#,
        )]);
        let dir = std::env::temp_dir().join(format!("voca-meeting-token-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("upload.flac");
        std::fs::write(&audio, b"fLaC").unwrap();
        let error = transcribe_meeting(&audio, Language::En, &server(url)).unwrap_err();
        assert!(error.contains("didn't accept this access token"), "{error}");
        let (head, _) = received.recv().unwrap();
        assert!(head.starts_with("GET /v1/me"));
    }

    #[test]
    fn meetings_get_time_for_a_long_transcription() {
        assert_eq!(meeting_timeout(0), Duration::from_secs(16 * 60));
        // An hour of 16 kHz stereo FLAC is about 130 MB.
        assert!(meeting_timeout(130_000_000) >= Duration::from_secs(45 * 60));
    }

    #[test]
    fn passes_on_the_servers_error_message() {
        let (url, _received) = stub_server(vec![(
            429,
            r#"{"error":{"code":"daily_limit","message":"You've used today's 60 minutes.","retryable":false}}"#,
        )]);
        let error = transcribe(&speech(), Language::En, &server(url)).unwrap_err();
        assert_eq!(error, "You've used today's 60 minutes.");
    }

    #[test]
    fn retries_once_when_the_server_says_so() {
        let (url, received) = stub_server(vec![
            (
                503,
                r#"{"error":{"code":"provider_error","message":"Deepgram is busy.","retryable":true}}"#,
            ),
            (200, r#"{"text":"Hello."}"#),
        ]);
        assert_eq!(
            transcribe(&speech(), Language::En, &server(url)).unwrap(),
            "Hello."
        );
        assert_eq!(received.iter().take(2).count(), 2);
    }

    #[test]
    fn gives_up_after_one_retry() {
        let busy =
            r#"{"error":{"code":"provider_error","message":"Deepgram is busy.","retryable":true}}"#;
        let (url, _received) = stub_server(vec![(503, busy), (503, busy)]);
        let error = transcribe(&speech(), Language::En, &server(url)).unwrap_err();
        assert_eq!(error, "Deepgram is busy.");
    }

    #[test]
    fn explains_when_the_address_is_not_a_voca_server() {
        let (url, _received) = stub_server(vec![(404, "Not Found")]);
        let error = transcribe(&speech(), Language::En, &server(url)).unwrap_err();
        assert!(error.contains("doesn't look like a Voca server"));
    }

    #[test]
    fn explains_when_the_server_is_not_running() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}");
        let error = transcribe(&speech(), Language::En, &server(url.clone())).unwrap_err();
        assert_eq!(
            error,
            format!("Can't reach the Voca server at {url}. Is it running?")
        );
    }

    #[test]
    fn silent_recordings_are_not_uploaded() {
        let silence = AudioClip {
            samples: vec![0.0; 16_000],
            sample_rate: 16_000,
        };
        let nowhere = server("http://127.0.0.1:9".into());
        let error = transcribe(&silence, Language::En, &nowhere).unwrap_err();
        assert!(error.contains("microphone permission"));
    }

    #[test]
    fn does_not_retry_after_a_timeout_or_a_server_error() {
        // A 5xx without a Voca error body (a crash, or a hosting proxy giving up): the server
        // may have transcribed the recording.
        for status in [500, 503] {
            let (url, received) =
                stub_server(vec![(status, "oops"), (200, r#"{"text":"Hello."}"#)]);
            let error = transcribe(&speech(), Language::En, &server(url)).unwrap_err();
            assert!(error.contains("had a problem"));
            assert_eq!(received.try_iter().count(), 1);
        }

        // A server that accepts the upload but never answers.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let failure = Client::builder()
            .timeout(Duration::from_millis(300))
            .build()
            .unwrap()
            .get(format!("http://{address}/"))
            .send()
            .unwrap_err();
        let failure = network_failure(&failure, "x");
        assert!(!failure.retryable);
        assert!(failure.message.contains("took too long"));
        drop(listener);
    }

    #[test]
    fn explains_a_failed_https_handshake() {
        // A server that answers in plain HTTP where HTTPS is expected.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let mut stream = stream.unwrap();
                let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
            }
        });
        let error = transcribe(&speech(), Language::En, &server(url.clone())).unwrap_err();
        assert_eq!(
            error,
            format!("Couldn't connect securely to {url}. Check the server's HTTPS certificate.")
        );
    }

    #[test]
    fn long_uploads_get_more_time() {
        assert_eq!(upload_timeout(32_000), Duration::from_secs(90));
        // Five minutes of 16 kHz audio is about 9.6 MB.
        assert!(upload_timeout(9_600_000) >= Duration::from_secs(240));
    }

    #[test]
    fn messages_fit_the_dictation_pill() {
        assert!(SILENCE_MESSAGE.chars().count() <= 85);
    }

    #[test]
    fn never_sends_the_token_over_plain_http_to_another_machine() {
        let remote = server("http://example.com".into());
        let error = transcribe(&speech(), Language::En, &remote).unwrap_err();
        assert!(error.contains("https://"));
        let error = check_connection(&remote).unwrap_err();
        assert!(error.contains("https://"));
    }

    #[test]
    fn needs_an_access_token() {
        let no_token = Server {
            url: "http://127.0.0.1:9".into(),
            token: None,
        };
        let error = transcribe(&speech(), Language::En, &no_token).unwrap_err();
        assert!(error.contains("access token"));
    }

    #[test]
    fn warm_up_tells_the_server_a_recording_is_coming() {
        let (url, received) = stub_server(vec![(204, "")]);
        warm_up(&server(url));
        let (head, _body) = received.recv().unwrap();
        assert!(head.starts_with("POST /v1/warmup "));
        assert!(
            head.to_lowercase()
                .contains("authorization: bearer voca_test")
        );
    }

    #[test]
    fn warm_up_never_sends_the_token_where_it_shouldnt() {
        // No token, or plain http to another machine: nothing is sent (and nothing fails).
        let (url, received) = stub_server(vec![(204, "")]);
        warm_up(&Server { url, token: None });
        warm_up(&server("http://example.com".into()));
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn checks_the_connection() {
        let (url, received) = stub_server(vec![(
            200,
            r#"{"user":"roman","minutesUsedToday":3.5,"dailyLimitMinutes":60.0}"#,
        )]);
        let account = check_connection(&server(url)).unwrap();
        assert_eq!(account.user, "roman");
        assert_eq!(account.minutes_used_today, 3.5);
        assert!(received.recv().unwrap().0.starts_with("GET /v1/me "));
    }
}
