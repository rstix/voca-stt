"""Per-user usage limits: requests per minute and minutes of audio per day (UTC).

Counters are kept in memory, so they reset when the server restarts. That's enough to stop a
runaway client or a leaked token from running up a large Deepgram bill; persistent accounting
can come with real accounts.
"""

import threading
import time
from collections import defaultdict, deque
from collections.abc import Callable
from datetime import UTC, date, datetime

from .errors import ApiError


def _utc_today() -> date:
    return datetime.now(UTC).date()


class UsageLimiter:
    def __init__(
        self,
        *,
        daily_limit_minutes: float,
        requests_per_minute: int,
        clock: Callable[[], float] = time.monotonic,
        today: Callable[[], date] = _utc_today,
    ):
        self.daily_limit_minutes = daily_limit_minutes
        self._daily_limit_seconds = daily_limit_minutes * 60
        self._requests_per_minute = requests_per_minute
        self._clock = clock
        self._today = today
        self._lock = threading.Lock()
        self._recent: dict[str, deque[float]] = defaultdict(deque)
        self._seconds_used: dict[tuple[str, date], float] = defaultdict(float)

    def admit(self, user: str) -> None:
        """Raises ApiError if `user` may not start another transcription now. Checked before
        the upload is read, so an over-limit client doesn't cost anything."""
        now = self._clock()
        with self._lock:
            recent = self._recent[user]
            while recent and now - recent[0] >= 60:
                recent.popleft()
            if len(recent) >= self._requests_per_minute:
                # Not "retryable": retrying right away would only hit the limit again.
                raise ApiError(
                    429,
                    "rate_limited",
                    "Too many dictations in the last minute. Wait a moment and try again.",
                )
            if self._seconds_used[(user, self._today())] >= self._daily_limit_seconds:
                raise self._daily_limit_error()
            recent.append(now)

    def reserve(self, user: str, seconds: float) -> "Reservation":
        """Counts a recording against today's limit before it is transcribed, so parallel
        requests can't all slip under it. Release the reservation if transcription fails."""
        with self._lock:
            key = (user, self._today())
            left = self._daily_limit_seconds - self._seconds_used[key]
            if left <= 0:
                raise self._daily_limit_error()
            if seconds > left:
                raise ApiError(
                    429,
                    "daily_limit",
                    f"Longer than the {_duration(left)} of dictation you have left today. "
                    "Resets at midnight UTC.",
                )
            self._seconds_used[key] += seconds
            return Reservation(self, key, seconds)

    def _add(self, key: tuple[str, date], seconds: float) -> None:
        with self._lock:
            self._seconds_used[key] += seconds

    def _release(self, key: tuple[str, date], seconds: float) -> None:
        with self._lock:
            self._seconds_used[key] = max(0.0, self._seconds_used[key] - seconds)

    def _daily_limit_error(self) -> ApiError:
        return ApiError(
            429,
            "daily_limit",
            f"You've used today's {self.daily_limit_minutes:g} minutes of dictation. "
            "The limit resets at midnight UTC.",
        )

    def minutes_used_today(self, user: str) -> float:
        with self._lock:
            return self._seconds_used[(user, self._today())] / 60


def _duration(seconds: float) -> str:
    """'45 seconds' or '2.5 minutes'. Rounded down, so it never promises more than is left."""
    if seconds < 60:
        whole = int(seconds)
        return f"{whole} second{'' if whole == 1 else 's'}"
    minutes = int(seconds / 6) / 10  # in tenths
    return f"{minutes:g} minute{'' if minutes == 1 else 's'}"


class Reservation:
    def __init__(self, limiter: UsageLimiter, key: tuple[str, date], seconds: float):
        self._limiter = limiter
        self._key = key
        self._seconds = seconds

    def release(self) -> None:
        """Gives the reserved time back (the transcription failed)."""
        self._limiter._release(self._key, self._seconds)

    def settle(self, measured_seconds: float) -> None:
        """Counts the length the speech service measured, if it's longer than what was reserved
        (a recording's header can under-report it)."""
        if measured_seconds > self._seconds:
            self._limiter._add(self._key, measured_seconds - self._seconds)
