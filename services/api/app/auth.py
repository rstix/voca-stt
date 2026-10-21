"""Per-user access tokens.

Each person gets a random token (shown once, when created). The server stores only its SHA-256
hash, in VOCA_TOKENS, so a leaked config doesn't leak usable tokens. Revoke someone by removing
their entry and restarting.
"""

import hashlib
import hmac
import secrets

from fastapi import Header

from .errors import ApiError

TOKEN_PREFIX = "voca_"  # noqa: S105 - a prefix, not a secret


def new_token() -> str:
    return TOKEN_PREFIX + secrets.token_urlsafe(32)


def hash_token(token: str) -> str:
    return hashlib.sha256(token.encode()).hexdigest()


class TokenRegistry:
    def __init__(self, hashes_to_users: dict[str, str]):
        self._users = hashes_to_users

    def __len__(self) -> int:
        return len(self._users)

    def user_for(self, token: str) -> str | None:
        presented = hash_token(token)
        user = None
        # Compare against every entry in constant time, so timing doesn't reveal a match.
        for stored, name in self._users.items():
            if hmac.compare_digest(presented, stored):
                user = name
        return user


def bearer_token(authorization: str | None = Header(default=None)) -> str:
    scheme, _, token = (authorization or "").partition(" ")
    if scheme.lower() != "bearer" or not token.strip():
        raise ApiError(401, "unauthorized", "Missing access token. Add it in Voca Settings.")
    return token.strip()
