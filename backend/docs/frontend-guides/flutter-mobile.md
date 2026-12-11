# Author: ahura
# Connecting Flutter (Mobile & Desktop) to STT-BE

## 1. Ed25519 Short-Lived Access + Rotating Refresh Tokens

Mobile clients should use token-family authentication with `DPoP` public-key binding rather than browser cookies:

1. Authenticate once via `POST /api/v1/auth/login`, then immediately call `POST /api/v1/auth/tokens/exchange` with `{ "dpop_public_key": "<device_pubkey_b64>" }`.
2. Persist `refresh_token` and the device private/public keypair in `flutter_secure_storage` (Keychain / Keystore). Keep the 5-minute `access_token` in RAM only.
3. Attach `Authorization: Bearer <access_token>` and `X-DPoP-Public-Key: <device_pubkey_b64>` on API calls.
4. Refresh proactively at `t = 240s` via `POST /api/v1/auth/tokens/refresh`. Serialize refresh calls behind a single Dart `Completer` lock so concurrent requests never send a spent `refresh_token` twice (which triggers family reuse revocation).

## 2. Low-Bandwidth Adaptive Playback & Audio-Only Fallback

1. Call `GET /api/v1/assets/{assetId}/playback` to obtain `master_playlist_url`, `low_bandwidth_hints.audio_fallback_url`, and the `stt_be_media` `Set-Cookie` header.
2. Pass the `Cookie: stt_be_media=...` header to `video_player` / `better_player` (`httpHeaders`).
3. On cellular connections with severe packet loss where video stalls, switch the player source directly to `low_bandwidth_hints.audio_fallback_url` (`48 kbps` mono AAC-LC fMP4 with HTTP `206 Range` byte-resume).
