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

### Start it automatically

So you don't have to keep a Terminal window open, let macOS start the server at every login:

```sh
cd services/api
uv run voca-api autostart on       # starts it now, and at every login; restarts it if it stops
uv run voca-api autostart status   # is it on, and is the server answering?
uv run voca-api autostart off      # stop it and remove it
```

Its output goes to `~/Library/Logs/voca-api.log` (Console.app shows it too). It runs the server
from this folder, so it reads this `.env`. After editing `.env` or updating the code (`git
pull`), run `uv run voca-api autostart on` again to restart it with the changes. Stop a server
running in a Terminal (Ctrl+C) before turning autostart on.

If the repository is in Documents, Desktop or Downloads, macOS may block the background server
from reading it ("Operation not permitted" in the log) or ask you to allow it. Allow it, or move
the repository somewhere else, such as `~/Developer`, and run `autostart on` again.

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

`POST /v1/meetings?language=…` is for meeting notes. The app sends the whole meeting after it
ends, as FLAC (or WAV): one channel, the person's microphone with their computer's audio
(everyone else) mixed in. (Older apps sent the two as separate channels, which still works.)
The server asks Deepgram to transcribe each channel and tell speakers apart, and answers with
segments in time order:
`{"segments": [{"start": 0.5, "end": 2.0, "channel": 0, "speaker": 0, "text": "…"}], …}`.
`speaker` numbers the people within a channel from 0; the app works out which one is the person
recording. For Czech, Deepgram's "10" for the word "ten" ("that") is turned back into "ten", in
dictations too. Meetings
can be up to 4 hours and `VOCA_MAX_MEETING_MB`, and count against their own daily allowance,
`VOCA_DAILY_MEETING_MINUTES`. The length is counted from the FLAC frames (not just the file's
header) before transcribing, and settled with the length Deepgram measured afterwards. The
answer also has `costUsd`: what Deepgram charged, estimated from that length, the number of
channels and `DEEPGRAM_USD_PER_MINUTE` (`null` with the fake provider). Deepgram's own usage
page has the exact amount.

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
| `DEEPGRAM_USD_PER_MINUTE` | `0.004333` ($0.26 an hour) | Deepgram's price per minute of audio (per channel), used to show what a meeting cost. The default is Nova-3 for recordings ("Pre-recorded"), as Deepgram's console shows under "Rate applied"; its pricing table's $0.0077 a minute is for live streaming, which Voca doesn't use. Set your plan's price if it differs |
| `VOCA_TOKENS` | (none) | `name:sha256` entries, comma-separated; create with `voca-api token <name>` |
| `VOCA_DAILY_LIMIT_MINUTES` | `60` | Minutes of audio per person per day |
| `VOCA_REQUESTS_PER_MINUTE` | `30` | Dictations per person per minute |
| `VOCA_MAX_UPLOAD_MB` | `15` | Largest accepted dictation upload |
| `VOCA_DAILY_MEETING_MINUTES` | `240` | Minutes of meeting notes per person per day (separate from dictation) |
| `VOCA_MAX_MEETING_MB` | `600` | Largest accepted meeting upload (the app sends about 1 MB a minute) |
| `VOCA_HOST`, `VOCA_PORT` | `127.0.0.1`, `8787` | Where to listen (`PORT` also works for the port, as hosts set it) |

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

## Hosting it for friends

The server ships as a container image (`services/api/Dockerfile`), so it runs on any host that
runs containers. No host is set up yet. Whichever you pick:

- **HTTPS is required.** The app refuses plain `http://` for anything but the Mac it runs on, so
  tokens are never sent unencrypted. Fly.io, Railway and Render all provide HTTPS automatically.
- **Configuration goes into the host's secret settings,** never into the image: at least
  `DEEPGRAM_API_KEY` and `VOCA_TOKENS`. The image listens on `0.0.0.0`, on port 8787 or on
  `PORT` if the host sets it (Railway and Render do).
- **Run exactly one instance, always on.** Usage limits are kept in memory, so two instances
  would each allow the full limit, and a stopped one forgets today's usage. Turn off "scale to
  zero" / auto-stop.
- **Pick a region near you,** and consider `DEEPGRAM_BASE_URL=https://api.eu.deepgram.com` to
  keep audio in the EU.
- Watch the logs for `daily_limit` and `provider_error`. Nova-3 costs roughly half a cent per
  minute, so set `VOCA_DAILY_LIMIT_MINUTES` to what you're happy to pay for.

Build and try the image locally (needs Docker):

```sh
cd services/api
docker build -t voca-api .
scripts/container-smoke-test.sh voca-api     # starts it with the fake provider and checks it
```

Example for Fly.io (not set up yet; check their current docs), from `services/api`:

```sh
fly launch --no-deploy --region fra          # creates fly.toml; set internal_port = 8787
fly secrets set DEEPGRAM_API_KEY=… VOCA_TOKENS=… DEEPGRAM_BASE_URL=https://api.eu.deepgram.com
fly deploy
fly scale count 1                            # one instance (see above)
```

In `fly.toml`, set `auto_stop_machines = "off"` and `min_machines_running = 1` under
`[http_service]`.

### Inviting a friend

On your computer, in `services/api`:

```sh
uv run voca-api token anna --server https://your-voca-server.example.com
```

It prints three things:

- **The `anna:…` entry.** Add it to `VOCA_TOKENS` in the host's secrets, comma-separated, and
  restart.
- **An invite code** (`voca://connect?server=…&token=…`). Send it to Anna privately: it works
  like a password. She pastes it into Voca's setup guide, in the access token field. That sets
  the server address and the token in one go, and checks the connection.
- **The plain token,** if she'd rather enter the address and token separately.

To revoke someone, delete their entry and restart. The app shows which server it's connected
to ("Connected to your-voca-server.example.com as anna"), so a mistyped or forged invite is
easy to spot.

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
