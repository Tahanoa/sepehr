# Author: ahura
# STT-BE Platform Backend

Hardened multi-tenant Rust backend for **STT-BE**, engineered by **ahura** for fortress-grade security, ultra-low-bandwidth adaptive streaming, and 100/100 headless SEO/GEO readiness.

## Core Capabilities

- **Fortress Cryptography & Zero-Trust Controls:** `Aes256Gcm` envelope encryption with per-record random DEKs, contextual AAD, KEK rotation, and irreversible crypto-shredding; `Zeroizing` & `RedactedSecret` memory scrubbing; `Argon2id` + pepper password hashing; strict `Ed25519` 5-minute access tokens + `DPoP` thumbprint binding + rotating refresh token families with replay reuse revocation; `__Host-stt_be_sid` (`SameSite=Strict`) cookies; SSRF egress blocker; BLAKE3 hash-chained `audit_logs`; PostgreSQL `FORCE ROW LEVEL SECURITY` (`0005_fortress_security.sql`); canary deception routes; stateless SHA-256 Hashcash PoW; and `<1ms` emergency `LockdownController`.
- **Ultra-Low-Bandwidth Streaming Engine:** CMAF fMP4 HLS packaging down to `144p` (`110 kbps`, 15 fps) plus a `48 kbps` mono AAC-LC `audio_only` survival rendition, tight `1.1x`/`1.5x` VBV pacing for lossy links, zero-copy HTTP `206 Partial Content` byte-range slicing, `ETag` (`304 Not Modified`), Brotli/Gzip playlist compression, and path-scoped signed edge cookies.
- **Education, Durable Chat & Extension Seams:** Multi-tenant RBAC (`org_admin`, `instructor`, `learner`, `guardian`, `platform_operator`), guardian minor-protection redaction, monotonic channel sequencing + transactional outbox + bounded WebSocket hub, Phase 5 P2P kill-switch + rendezvous, and Phase 6 `LiveRoomProvider` SFU adapter seam.
- **100/100 Headless SEO/GEO & Multi-Frontend Guides:** `/robots.txt`, `/sitemap.xml`, `/.well-known/security.txt`, and `/api/v1/public/seo/*` delivering calibrated metadata, OpenGraph/Twitter cards, `hreflang`, and Schema.org `@graph` JSON-LD, paired with stack guides in [docs/frontend-guides/README.md](docs/frontend-guides/README.md).

## Workspace Structure

- `crates/STT-BE-contracts` - Request/response DTOs, error envelopes, SEO & OpenAPI schemas
- `crates/STT-BE-domain` - Domain entities, UUIDv7 IDs, RBAC policy, boundary newtypes, media FSM
- `crates/STT-BE-infra` - AES-256-GCM envelope cipher, Ed25519 tokens, SSRF guard, PG/in-memory repos, FFmpeg pipeline
- `crates/STT-BE-api` - Axum control plane, Fortress shield, WebSocket hub, zero-copy media & SEO handlers
- `crates/STT-BE-worker` - Lease-renewing background worker (`media_inspect`, `media_transcode`, `maintenance`)
- `sdk/STT-BE-client` - Typed TypeScript client (`@stt-be/client`)
- `deploy/fortress/` - Distroless Dockerfiles, Seccomp syscall whitelist, Sysctl & Cilium zero-trust policies
- `docs/frontend-guides/` - Integration guides for Next.js, React/Vite, Nuxt, SvelteKit, Flutter, and Tauri
- `docs/security/fortress-100-matrix.md` - 1-to-100 Fortress security traceability matrix

## Verification

```powershell
cargo fmt --all -- --check
cargo test --workspace
cargo build --workspace --bins
python scripts/seo_and_hygiene_audit.py
python scripts/integrity_seal.py generate
python scripts/integrity_seal.py verify
```
