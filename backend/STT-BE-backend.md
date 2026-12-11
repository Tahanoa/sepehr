# Author: ahura
# STT-BE Backend - Execution Checklist

## Phase 0: Scope Lock, ADRs & E2E Spike
- [x] Cargo workspace, `rust-toolchain.toml`, `deny.toml`, strict lints
- [x] `docker-compose.dev.yml`, Nginx signed-cookie sim, rootless `Dockerfile.{api,worker}`
- [x] Architecture Decision Records (`ADR-001` .. `ADR-008`)
- [x] `JobQueue` trait (`PgJobQueue` + `InMemoryJobQueue`) with lease heartbeats & reclaim
- [x] Sandboxed `ffprobe` quarantine + `ffmpeg` CMAF HLS + `hashes.json` + atomic publish spike

## Phase 1: Foundation, Identity, Sessions & Multi-Tenant Isolation
- [x] `stt-be-contracts` (OpenAPI DTOs, Error envelope, WS/Media schemas)
- [x] `stt-be-domain` (UUIDv7, Entities, 5-role RBAC + Guardian policy, Media FSM, Quota/Ladder)
- [x] `migrations/0001_identity_and_tenancy.sql` (Composite FKs, Sessions, Idempotency, Audit)
- [x] `stt-be-infra` (`BLAKE3` sessions, CSRF HMAC, `Semaphore`-bounded `Argon2id`, `CdnCookieSigner`)
- [x] `stt-be-api` (`/auth/*`, `/me`, `/organizations/*`, `/memberships/*`, `/guardian-links/*`, `/health/*`, `/api/v1/openapi.json`)
- [x] Automated Phase 0 + Phase 1 unit, security (IDOR/CSRF/Session revocation), & media crash-recovery tests

## Phase 2: Education Domain & Durable Real-Time Chat
- [x] `migrations/0002_education_and_chat.sql`
- [x] Courses, Classes, Enrollments, Channels APIs
- [x] Transactional `seq` + `outbox_events` + `Idempotency-Key` + `PATCH` optimistic `version`
- [x] WebSocket Gateway (Origin check, bounded outbound queue, heartbeat, gap resync)

## Phase 3: Recorded Video (VOD) API & Pipeline Integration
- [x] `migrations/0003_media_assets.sql`
- [x] Direct S3 multipart initiation + completion + org quota reservation
- [x] End-to-end Worker orchestration (`inspect` -> `transcode` -> `maintenance`)
- [x] Private HLS signed-cookie playback & sanitized job status endpoint

## Phase 4: Observability, Load Tests & Extension Seams
- [x] Typed OpenAPI TS client (`openapi.json`, `contracts/openapi.v1.json`, `sdk/STT-BE-client/`)
- [x] OpenTelemetry config + Prometheus `/metrics` + security headers (`nginx.conf`, `security_headers_middleware`)
- [x] `k6` pilot load suite (`tests/load/pilot_profile.js`), CI pipeline, & PITR restore runbook
- [x] Phase 5 P2P kill-switch & rendezvous seam + Phase 6 `LiveRoomProvider` SFU adapter seam

## Phase F0-F6: STT-BE Rebrand, Fortress Hardening, Low-Bandwidth Streaming & Headless SEO
- [x] Complete folder, crate, SDK, metric, cookie, and config rebrand to `STT-BE` with `Author: ahura` attribution and zero em-dashes
- [x] `AES-256-GCM` envelope encryption (`EnvelopeCipher`, AAD, KEK rotation, crypto-shredding), `Zeroize` / `RedactedSecret`, `Ed25519` + `DPoP` + refresh family reuse revocation, SSRF blocker, BLAKE3 hash-chained `audit_logs`, and PostgreSQL `RLS` (`0005_fortress_security.sql`)
- [x] Active deception canary traps, stateless SHA-256 Hashcash PoW, JSON depth guard (`16`), `<1ms` emergency `LockdownController`, and `deploy/fortress/` manifests + `sonar-project.properties`
- [x] Ultra-low-bandwidth streaming (`48 kbps` `audio_only` survival stream, `144p` `110 kbps` 15fps tier, tight `1.1x`/`1.5x` VBV pacing, HTTP `206 Range` slicing, `304 ETag`, Brotli/Gzip playlists)
- [x] 100/100 Headless SEO & GEO (`/robots.txt`, `/sitemap.xml`, `/.well-known/security.txt`, `/api/v1/public/seo/*` Schema.org JSON-LD) + 6 frontend stack guides (`docs/frontend-guides/`)

## Phase X: Final Verification
- [x] `cargo fmt --all -- --check`
- [x] `cargo test --workspace` (33/33 passed, 0 warnings)
- [x] `cargo build --workspace --bins` + `seo_and_hygiene_audit.py` + `integrity_seal.py` + `security_scan.py` + `api_validator.py` green

## PHASE X COMPLETE
