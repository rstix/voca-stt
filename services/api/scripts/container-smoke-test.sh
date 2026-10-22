#!/usr/bin/env bash
# Starts the server image with the fake provider and checks it answers the way the app expects:
# health, sign-in, warmup and a Czech transcription. Run from services/api after building:
#
#   docker build -t voca-api . && scripts/container-smoke-test.sh voca-api
set -euo pipefail

IMAGE="${1:-voca-api}"
NAME="voca-smoke-$$"
PORT=18787
TOKEN="voca_smoke-test-token"
HASH=$(printf %s "$TOKEN" | sha256sum | cut -d' ' -f1)
URL="http://127.0.0.1:$PORT"

# PORT is how hosts like Railway and Render pass the port; the image must honour it.
docker run -d --name "$NAME" -p "$PORT:8080" -e PORT=8080 \
  -e VOCA_PROVIDER=fake -e VOCA_TOKENS="smoke:$HASH" "$IMAGE" >/dev/null
cleanup() {
  local status=$?
  # The server's log helps when a check failed.
  [[ $status -ne 0 ]] && docker logs "$NAME" 2>&1 | tail -20
  docker rm -f "$NAME" >/dev/null 2>&1 || true
}
trap cleanup EXIT

for _ in $(seq 30); do
  curl -sf "$URL/health" >/dev/null && break
  sleep 1
done

check() {  # description, expected, actual
  if [[ "$3" != *"$2"* ]]; then
    echo "FAIL: $1: expected '$2', got '$3'" >&2
    exit 1
  fi
  echo "ok: $1"
}

check "health" '"status":"ok"' "$(curl -s "$URL/health")"
check "unknown token refused" "401" "$(curl -s -o /dev/null -w '%{http_code}' "$URL/v1/me")"
check "sign-in" '"user":"smoke"' "$(curl -s -H "Authorization: Bearer $TOKEN" "$URL/v1/me")"
check "warmup" "204" "$(curl -s -o /dev/null -w '%{http_code}' -X POST \
  -H "Authorization: Bearer $TOKEN" "$URL/v1/warmup")"

WAV=$(mktemp)
python3 - "$WAV" <<'PY'
import math, struct, sys, wave
with wave.open(sys.argv[1], "wb") as recording:
    recording.setnchannels(1)
    recording.setsampwidth(2)
    recording.setframerate(16000)
    tone = (int(3000 * math.sin(2 * math.pi * 440 * i / 16000)) for i in range(32000))
    recording.writeframes(b"".join(struct.pack("<h", sample) for sample in tone))
PY
check "Czech transcription" "žluťoučký" "$(curl -s -X POST "$URL/v1/transcriptions?language=cs" \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: audio/wav" --data-binary "@$WAV")"
# The same tone as a one-channel meeting: the fake provider answers with three speakers.
check "meeting notes" '"speaker":1' "$(curl -s -X POST "$URL/v1/meetings?language=cs" \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: audio/wav" --data-binary "@$WAV")"
rm -f "$WAV"

check "runs as a non-root user" "voca" "$(docker exec "$NAME" id -un)"
check "no .env in the image" "absent" "$(docker exec "$NAME" sh -c 'ls /app/.env 2>/dev/null || echo absent')"
echo "Container smoke test passed."
