# The Voca server

`services/api` is a small FastAPI service. The desktop app uploads each finished recording; the
server sends it to Deepgram and returns the text. It exists so the Deepgram API key never ships
inside the app, and so each person gets their own revocable token and daily limit.

## Run it on your Mac

You need [uv](https://docs.astral.sh/uv/) (`brew install uv`). It installs the right Python by
itself.

```sh
cd services/api
uv run voca-api setup roman
```

`setup` asks for your Deepgram key from <https://console.deepgram.com> (typing is hidden, so the
key doesn't end up in your shell history). Press Enter without a key to start in **test mode**,
which answers every dictation with a fixed sentence in the chosen language. It then writes `.env`
(readable only by you) and prints your access token. It never overwrites an existing `.env`.

To set things up by hand instead: `cp .env.example .env`, run `uv run voca-api token roman`, and
put your key and the printed `roman:…` line in `.env`. For several people, separate the
`VOCA_TOKENS` entries with commas.

Start it:

```sh
uv run voca-api                  # listens on http://127.0.0.1:8787
```

Then, in Voca Settings → Transcription:

1. Leave the server address as `http://127.0.0.1:8787`.
2. Paste the `voca_…` token and click **Save**.
3. Click **Test connection**. It should say "Connected as roman".

If something in `.env` is missing or wrong, the server refuses to start and says what to fix.

## What the app sends

`POST /v1/transcriptions?language=en|cs|es` with `Authorization: Bearer <token>` and the
recording as 16 kHz mono 16-bit WAV (about 32 KB per second). The answer is
`{"text": "…", "language": "cs", "durationSeconds": 3.2}`.

Errors always look like `{"error": {"code": "…", "message": "…", "retryable": true|false}}`. The
app shows `message` as is, and retries once when `retryable` is true. Only failures where
retrying is safe and might help are retryable (Deepgram busy or unreachable). A timeout or a
dropped connection isn't: Deepgram may still be working on the first request, and would bill
twice. For the same reason those still count against the daily limit.

| Code | When |
| ---- | ---- |
| `unauthorized` (401) | Missing or unknown token |
| `invalid_audio` (400), `unsupported_media_type` (415) | Not a WAV recording |
| `too_large` / `too_long` (413) | Over 15 MB, or over 5 minutes |
| `rate_limited` (429) | More than `VOCA_REQUESTS_PER_MINUTE` in a minute |
| `daily_limit` (429) | Used `VOCA_DAILY_LIMIT_MINUTES` today, or the recording is longer than what's left (resets at midnight UTC) |
| `provider_error` (422/502/503/504) | Deepgram refused, failed or was unreachable; the message says which |

`POST /v1/warmup` (answers 204) is sent by the app when someone presses the shortcut. The server
then opens its connection to Deepgram while they're still speaking, and keeps it open for a
minute, so the transcription doesn't wait for a new connection. It sends at most one request
to Deepgram every 10 seconds for this (a free one: listing projects), however often it's called.

`GET /v1/me` reports who a token belongs to and today's usage. The app's "Test connection" uses
it. `GET /health` needs no token.

## Configuration

All settings come from environment variables, or from `.env` in `services/api`:

| Variable | Default | Meaning |
| -------- | ------- | ------- |
| `VOCA_PROVIDER` | `deepgram` | `deepgram`, or `fake` for testing without a key |
| `DEEPGRAM_API_KEY` | (none) | Required for `deepgram` |
| `DEEPGRAM_MODEL` | `nova-3` | Deepgram model |
| `DEEPGRAM_BASE_URL` | `https://api.deepgram.com` | `https://api.eu.deepgram.com` uses Deepgram's EU servers: closer to Europe, and the audio stays in the EU |
| `VOCA_TOKENS` | (none) | `name:sha256` entries, comma-separated; create with `voca-api token <name>` |
| `VOCA_DAILY_LIMIT_MINUTES` | `60` | Minutes of audio per person per day |
| `VOCA_REQUESTS_PER_MINUTE` | `30` | Dictations per person per minute |
| `VOCA_MAX_UPLOAD_MB` | `15` | Largest accepted upload |
| `VOCA_HOST`, `VOCA_PORT` | `127.0.0.1`, `8787` | Where to listen |

## Privacy and security

- **The Deepgram key** is read from the environment and never leaves the server or appears in
  logs or error messages.
- **Access tokens:** the server stores only their SHA-256 hashes. To revoke someone, delete their
  entry and restart. The app keeps your token in an owner-only file
  (`~/Library/Application Support/com.vocastt.desktop/credentials.json`) and never shows it
  again after saving. It moves to the macOS Keychain once the app is signed with a stable
  identity: unsigned rebuilds would trigger a Keychain password prompt after every update.
- **Audio and transcripts** live in memory for the length of one request and are never logged
  or stored. Logs record who, how long, which language and how fast.
- **Limits** are kept in memory, so they reset when the server restarts. That's enough to stop a
  runaway client or a leaked token from running up a bill; real accounts would need persistent
  accounting.

## Hosting it for friends (later)

Not set up yet. When you're ready:

- Run the same command on a small always-on host, ideally in the EU near you: a container on
  Fly.io, Railway, Render, or a small VPS. Put the variables in the host's secret settings, not
  in a file.
- It **must** sit behind HTTPS. The app refuses plain `http://` for anything but this Mac, so
  tokens are never sent unencrypted. Most hosts above provide HTTPS automatically.
- Give each friend their own token (`voca-api token anna`) and a daily limit you're happy to pay
  for. Nova-3 costs roughly half a cent per minute.
- Have the host restart the process on failure, and watch the logs for `daily_limit` and
  `provider_error`.

## Development

```sh
cd services/api
uv run pytest                      # tests use a fake Deepgram; no key or network needed
uv run ruff check . && uv run ruff format --check .
```

The code:

- `app/main.py`: routes and request handling.
- `app/providers/`: the speech services behind a small interface, so adding one doesn't touch
  the routes or the app.
- `app/auth.py`, `app/limits.py`, `app/config.py`: tokens, limits and configuration.
