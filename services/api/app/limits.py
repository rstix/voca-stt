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

    def check(self, user: str) -> None:
        """Raises ApiError if `user` may not start another transcription now."""
        now = self._clock()
        with self._lock:
            recent = self._recent[user]
            while recent and now - recent[0] >= 60:
                recent.popleft()
            if len(recent) >= self._requests_per_minute:
                raise ApiError(
                    429,
                    "rate_limited",
                    "Too many dictations in the last minute. Wait a moment and try again.",
                    retryable=True,
                )
            if self._seconds_used[(user, self._today())] >= self._daily_limit_seconds:
                raise ApiError(
                    429,
                    "daily_limit",
                    f"You've used today's {self.daily_limit_minutes:g} minutes of dictation. "
                    "The limit resets at midnight UTC.",
                )
            recent.append(now)

    def record(self, user: str, seconds: float) -> None:
        with self._lock:
            self._seconds_used[(user, self._today())] += seconds

    def minutes_used_today(self, user: str) -> float:
        with self._lock:
            return self._seconds_used[(user, self._today())] / 60
