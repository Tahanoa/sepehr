// Author: ahura
import http from "k6/http";
import { check, sleep } from "k6";

// Pilot target load profile (Blueprint v1.1 Page 26):
// 20,000 learners in pilot tenant, ~1,000 peak concurrent active users,
// read <= 50 RPS, write <= 10 RPS, chat <= 30 msg/s, VOD playback grants <= 5/s.
const BASE_URL = __ENV.STT_BE_BASE_URL || "http://127.0.0.1:3000";
const LOGIN_EMAIL = __ENV.STT_BE_TEST_EMAIL || "";
const LOGIN_PASSWORD = __ENV.STT_BE_TEST_PASSWORD || "";
const ORG_ID = __ENV.STT_BE_ORG_ID || "";
const CHANNEL_ID = __ENV.STT_BE_CHANNEL_ID || "";
const ASSET_ID = __ENV.STT_BE_ASSET_ID || "";

export const options = {
  scenarios: {
    control_plane_reads: {
      executor: "constant-arrival-rate",
      rate: 50,
      timeUnit: "1s",
      duration: "60s",
      preAllocatedVUs: 25,
      maxVUs: 100,
      exec: "readWorkload",
    },
    chat_writes: {
      executor: "constant-arrival-rate",
      rate: 30,
      timeUnit: "1s",
      duration: "60s",
      preAllocatedVUs: 15,
      maxVUs: 60,
      exec: "chatWriteWorkload",
    },
    vod_playback_grants: {
      executor: "constant-arrival-rate",
      rate: 5,
      timeUnit: "1s",
      duration: "60s",
      preAllocatedVUs: 5,
      maxVUs: 20,
      exec: "vodGrantWorkload",
    },
  },
  thresholds: {
    http_req_failed: ["rate<0.01"],
    "http_req_duration{kind:read}": ["p(95)<200"],
    "http_req_duration{kind:write}": ["p(95)<350"],
    "http_req_duration{kind:playback}": ["p(95)<300"],
  },
};

export function setup() {
  if (!LOGIN_EMAIL || !LOGIN_PASSWORD) {
    return { csrfToken: "" };
  }
  const res = http.post(
    `${BASE_URL}/api/v1/auth/login`,
    JSON.stringify({ username_or_email: LOGIN_EMAIL, password: LOGIN_PASSWORD }),
    { headers: { "Content-Type": "application/json" } },
  );
  check(res, { "login succeeded": (r) => r.status === 200 });
  const body = res.json();
  return { csrfToken: body ? body.csrf_token : "" };
}

export function readWorkload() {
  const healthRes = http.get(`${BASE_URL}/health/ready`, { tags: { kind: "read" } });
  check(healthRes, { "ready ok": (r) => r.status === 200 });

  if (ORG_ID) {
    const coursesRes = http.get(`${BASE_URL}/api/v1/organizations/${ORG_ID}/courses`, {
      tags: { kind: "read" },
    });
    check(coursesRes, { "courses 200": (r) => r.status === 200 });
  }
  sleep(0.05);
}

export function chatWriteWorkload(data) {
  if (!CHANNEL_ID || !data.csrfToken) {
    return;
  }
  const idempotencyKey = `k6-${__VU}-${__ITER}-${Date.now()}`;
  const res = http.post(
    `${BASE_URL}/api/v1/channels/${CHANNEL_ID}/messages`,
    JSON.stringify({ body: `pilot load message ${__VU}:${__ITER}` }),
    {
      headers: {
        "Content-Type": "application/json",
        "X-CSRF-Token": data.csrfToken,
        "Idempotency-Key": idempotencyKey,
      },
      tags: { kind: "write" },
    },
  );
  check(res, { "chat write 201": (r) => r.status === 201 });
}

export function vodGrantWorkload() {
  if (!ASSET_ID) {
    return;
  }
  const res = http.get(`${BASE_URL}/api/v1/assets/${ASSET_ID}/playback`, {
    tags: { kind: "playback" },
  });
  check(res, { "playback grant 200": (r) => r.status === 200 });
}
