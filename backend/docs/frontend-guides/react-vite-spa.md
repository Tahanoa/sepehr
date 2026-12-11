# Author: ahura
# Connecting React + Vite SPA to STT-BE

## 1. SDK Setup

Import `SttBeClient` from `sdk/STT-BE-client/src/client.ts` (or publish `@stt-be/client` into your workspace pnpm/npm monorepo):

```ts
import { SttBeClient } from "@stt-be/client";

export const api = new SttBeClient(import.meta.env.VITE_STT_BE_API_URL);
```

## 2. Authentication & SameSite=Strict Cookies

Serve your SPA from the same site (or reverse-proxy `/api` and `/media` in `vite.config.ts` during development) so `__Host-stt_be_sid` (`SameSite=Strict`) cookies attach automatically:

```ts
// vite.config.ts
export default {
  server: {
    proxy: {
      "/api": { target: "http://127.0.0.1:3000", changeOrigin: false, ws: true },
      "/media": { target: "http://127.0.0.1:3000", changeOrigin: false },
    },
  },
};
```

## 3. Solving Proof-of-Work Challenges (When Triggered)

```ts
export async function solvePow(challenge: string, bits: number): Promise<string> {
  const enc = new TextEncoder();
  for (let counter = 0; ; counter++) {
    const candidate = `${challenge}:${counter}`;
    const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", enc.encode(candidate)));
    let zeroBits = 0;
    for (const byte of hash) {
      if (byte === 0) {
        zeroBits += 8;
      } else {
        zeroBits += Math.clz32(byte) - 24;
        break;
      }
    }
    if (zeroBits >= bits) return candidate;
  }
}
```

## 4. Real-Time Channel WebSocket + Gap Recovery

1. Open `wss://<host>/api/v1/channels/${channelId}/ws`.
2. Send `{ "type": "typing" }` for ephemeral presence.
3. Store highest received `seq` per channel. On `onclose` (`4008` slow consumer or transient drop), reconnect with exponential jitter and call `GET /api/v1/channels/${channelId}/messages?after_seq=${lastSeq}` to fill missed messages without duplicates. If closed with code `4001`, redirect to login.
