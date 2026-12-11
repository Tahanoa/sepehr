# Author: ahura
# Connecting Tauri v2 Desktop to STT-BE

## 1. Rust IPC Command BFF Pattern

Keep tokens out of the webview JavaScript context by executing `STT-BE` API requests inside Tauri Rust `#[tauri::command]` handlers backed by OS Keychain (`keyring` crate) storage:

1. Exchange login session for a `DPoP`-bound token family (`POST /api/v1/auth/tokens/exchange`).
2. Store the rotating `refresh_token` in Windows Credential Manager / macOS Keychain / Linux Secret Service.
3. Expose typed Tauri commands (`list_courses`, `send_message`, `authorize_playback`) to the frontend UI.

## 2. Resilient Offline-Friendly Segment Caching

Because `STT-BE` serves `/media/*` segments with deterministic SHA-256 `hashes.json`, strong `ETag` (`304 Not Modified`), and `Range: bytes=start-end` (`206 Partial Content`), Tauri desktop clients can resume interrupted segment downloads from local disk offsets and verify every `.m4s` chunk against `hashes.json` before playback.
