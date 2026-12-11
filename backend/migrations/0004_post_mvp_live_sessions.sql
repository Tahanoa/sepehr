-- Author: ahura
-- Phase 6: Post-MVP Interactive Live Classroom Schema (Dormant during MVP)

CREATE TABLE IF NOT EXISTS live_sessions (
    id UUID PRIMARY KEY,
    organization_id UUID NOT NULL REFERENCES organizations(id),
    class_id UUID NOT NULL,
    room_name TEXT NOT NULL CHECK (char_length(trim(room_name)) BETWEEN 1 AND 160),
    provider TEXT NOT NULL CHECK (provider IN ('livekit')),
    status TEXT NOT NULL CHECK (status IN ('scheduled', 'live', 'ended', 'cancelled')),
    host_user_id UUID NOT NULL REFERENCES users(id),
    scheduled_at TIMESTAMPTZ,
    started_at TIMESTAMPTZ,
    ended_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (organization_id, id),
    UNIQUE (organization_id, room_name),
    FOREIGN KEY (organization_id, class_id)
        REFERENCES classes (organization_id, id)
);

CREATE INDEX IF NOT EXISTS idx_live_sessions_org_class
    ON live_sessions (organization_id, class_id, status);

CREATE TABLE IF NOT EXISTS live_participants (
    id UUID PRIMARY KEY,
    organization_id UUID NOT NULL REFERENCES organizations(id),
    live_session_id UUID NOT NULL,
    user_id UUID NOT NULL REFERENCES users(id),
    membership_id UUID NOT NULL,
    participant_role TEXT NOT NULL CHECK (participant_role IN ('host', 'speaker', 'viewer')),
    joined_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    left_at TIMESTAMPTZ,
    FOREIGN KEY (organization_id, live_session_id)
        REFERENCES live_sessions (organization_id, id) ON DELETE CASCADE,
    FOREIGN KEY (organization_id, membership_id)
        REFERENCES memberships (organization_id, id)
);

CREATE INDEX IF NOT EXISTS idx_live_participants_session
    ON live_participants (organization_id, live_session_id, joined_at DESC);
