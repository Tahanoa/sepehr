# Author: ahura
# STT-BE Frontend Integration Guides

**STT-BE** is a strictly headless multi-tenant educational control plane, low-bandwidth media server, and SEO/GEO metadata backend. Zero frontend UI is bundled inside this repository so web, mobile, and desktop teams can attach any client stack cleanly.

## Stack Guides

1. [Next.js App Router (SSR / ISR + 100/100 SEO)](./nextjs-app-router.md)
2. [React + Vite SPA](./react-vite-spa.md)
3. [Vue 3 / Nuxt 3](./vue-nuxt.md)
4. [SvelteKit](./sveltekit.md)
5. [Flutter (iOS / Android / Desktop)](./flutter-mobile.md)
6. [Tauri v2 Desktop](./tauri-desktop.md)

## Core Connection Contracts

| Capability | Endpoint / Mechanism | Client Requirement |
| --- | --- | --- |
| **Browser Session Auth** | `POST /api/v1/auth/login` | Send `credentials: "include"` and `Origin`. Stores `__Host-stt_be_sid` (`SameSite=Strict`, `HttpOnly`, `Secure`). Echo `csrf_token` in `X-CSRF-Token` on `POST`/`PUT`/`PATCH`/`DELETE`. |
| **Short-Lived Ed25519 + DPoP Auth** | `POST /api/v1/auth/tokens/exchange`, `POST /api/v1/auth/tokens/refresh` | Mint 5-minute `sttv1.*` Ed25519 access tokens + rotating refresh tokens. Replay of a spent refresh token revokes the entire token family immediately. |
| **Bot / Burst Proof-of-Work** | `GET /api/v1/auth/pow-challenge` | When `428 POW_REQUIRED` is returned on login, solve `<challenge>:<counter>` with `difficulty_bits` leading SHA-256 zero bits and pass `X-STT-BE-PoW`. |
| **Idempotent Mutations** | `Idempotency-Key: <uuidv7>` | Pass a unique UUID on message sends and upload initiations to guarantee safe retries on unstable networks. |
| **Real-Time Chat & Gap Resync** | `GET /api/v1/channels/{id}/ws` | Connect with valid `Origin` and session cookie. Track `seq`; on reconnect fetch `GET /api/v1/channels/{id}/messages?after_seq=<last_seq>`. |
| **Low-Bandwidth VOD Streaming** | `GET /api/v1/assets/{id}/playback` | Sets path-scoped `stt_be_media` cookie and returns `low_bandwidth_hints` (`audio_only/playlist.m3u8` at 48 kbps, `144p` at 110 kbps, HTTP `206 Range` resume, `ETag` `304`, Brotli playlists). |
| **100/100 Headless SEO & GEO** | `GET /api/v1/public/seo/...`, `/sitemap.xml`, `/robots.txt` | SSR/ISR frontends fetch pre-calibrated 50-60 char `<title>`, 150-160 char `meta_description`, OpenGraph, Twitter Card, `hreflang`, and Schema.org `@graph` JSON-LD. |
