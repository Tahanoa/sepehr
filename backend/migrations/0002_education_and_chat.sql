-- Author: ahura
-- Phase 2: Education Hierarchy (Courses, Classes, Enrollments) + Durable Chat & Outbox

CREATE TABLE IF NOT EXISTS courses (
    id UUID PRIMARY KEY,
    organization_id UUID NOT NULL REFERENCES organizations(id),
    title TEXT NOT NULL CHECK (char_length(trim(title)) BETWEEN 1 AND 200),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'archived')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (organization_id, id)
);

CREATE INDEX IF NOT EXISTS idx_courses_org_created
    ON courses (organization_id, created_at DESC, id DESC);

CREATE TABLE IF NOT EXISTS classes (
    id UUID PRIMARY KEY,
    organization_id UUID NOT NULL REFERENCES organizations(id),
    course_id UUID NOT NULL,
    title TEXT NOT NULL CHECK (char_length(trim(title)) BETWEEN 1 AND 200),
    instructor_user_id UUID REFERENCES users(id),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'archived')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (organization_id, id),
    FOREIGN KEY (organization_id, course_id)
        REFERENCES courses (organization_id, id)
);

CREATE INDEX IF NOT EXISTS idx_classes_org_created
    ON classes (organization_id, created_at DESC, id DESC);

CREATE TABLE IF NOT EXISTS enrollments (
    id UUID PRIMARY KEY,
    organization_id UUID NOT NULL REFERENCES organizations(id),
    class_id UUID NOT NULL,
    user_id UUID NOT NULL REFERENCES users(id),
    membership_id UUID NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('active', 'completed', 'suspended', 'revoked')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (class_id, user_id),
    FOREIGN KEY (organization_id, class_id)
        REFERENCES classes (organization_id, id),
    FOREIGN KEY (organization_id, membership_id)
        REFERENCES memberships (organization_id, id)
);

CREATE INDEX IF NOT EXISTS idx_enrollments_user_org
    ON enrollments (organization_id, user_id, status);

CREATE TABLE IF NOT EXISTS channels (
    id UUID PRIMARY KEY,
    organization_id UUID NOT NULL REFERENCES organizations(id),
    class_id UUID,
    name TEXT NOT NULL CHECK (char_length(trim(name)) BETWEEN 1 AND 160),
    visibility TEXT NOT NULL CHECK (visibility IN ('private', 'class_scoped', 'org_public')),
    last_seq BIGINT NOT NULL DEFAULT 0 CHECK (last_seq >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (organization_id, id),
    FOREIGN KEY (organization_id, class_id)
        REFERENCES classes (organization_id, id)
);

CREATE TABLE IF NOT EXISTS channel_members (
    channel_id UUID NOT NULL,
    organization_id UUID NOT NULL,
    user_id UUID NOT NULL REFERENCES users(id),
    membership_id UUID NOT NULL,
    added_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (channel_id, user_id),
    FOREIGN KEY (organization_id, channel_id)
        REFERENCES channels (organization_id, id) ON DELETE CASCADE,
    FOREIGN KEY (organization_id, membership_id)
        REFERENCES memberships (organization_id, id)
);

CREATE TABLE IF NOT EXISTS messages (
    id UUID PRIMARY KEY,
    organization_id UUID NOT NULL,
    channel_id UUID NOT NULL,
    seq BIGINT NOT NULL CHECK (seq > 0),
    sender_id UUID NOT NULL REFERENCES users(id),
    body TEXT NOT NULL,
    attachment_asset_id UUID,
    version INTEGER NOT NULL DEFAULT 1 CHECK (version > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    edited_at TIMESTAMPTZ,
    deleted_at TIMESTAMPTZ,
    UNIQUE (channel_id, seq),
    FOREIGN KEY (organization_id, channel_id)
        REFERENCES channels (organization_id, id)
);

CREATE INDEX IF NOT EXISTS idx_messages_channel_seq
    ON messages (channel_id, seq DESC);

CREATE TABLE IF NOT EXISTS message_receipts (
    channel_id UUID NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    last_read_seq BIGINT NOT NULL DEFAULT 0 CHECK (last_read_seq >= 0),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (channel_id, user_id)
);

CREATE TABLE IF NOT EXISTS outbox_events (
    id UUID PRIMARY KEY,
    organization_id UUID NOT NULL,
    channel_id UUID NOT NULL,
    seq BIGINT NOT NULL,
    event_type TEXT NOT NULL,
    payload JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    published_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_outbox_unpublished
    ON outbox_events (created_at ASC, id ASC)
    WHERE published_at IS NULL;
