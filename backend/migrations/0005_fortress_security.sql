-- Author: ahura
-- Phase F2: Fortress Security (Crypto-Shredding, Refresh Families, Hash-Chained Audit, RLS, Catalog SEO)

CREATE TABLE IF NOT EXISTS subject_encryption_keys (
    subject_id UUID PRIMARY KEY,
    organization_id UUID REFERENCES organizations(id),
    kek_version INTEGER NOT NULL CHECK (kek_version > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    shredded_at TIMESTAMPTZ
);

CREATE TABLE IF NOT EXISTS refresh_token_families (
    id UUID PRIMARY KEY,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    dpop_jkt TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    revoked_at TIMESTAMPTZ,
    revoke_reason TEXT
);

CREATE INDEX IF NOT EXISTS idx_refresh_families_user
    ON refresh_token_families (user_id, revoked_at);

CREATE TABLE IF NOT EXISTS refresh_tokens (
    token_hash BYTEA PRIMARY KEY CHECK (octet_length(token_hash) = 32),
    family_id UUID NOT NULL REFERENCES refresh_token_families(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ,
    replaced_by_hash BYTEA,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_refresh_tokens_family
    ON refresh_tokens (family_id);

ALTER TABLE audit_logs
    ADD COLUMN IF NOT EXISTS chain_seq BIGINT,
    ADD COLUMN IF NOT EXISTS prev_hash BYTEA,
    ADD COLUMN IF NOT EXISTS entry_hash BYTEA;

CREATE UNIQUE INDEX IF NOT EXISTS idx_audit_logs_chain_seq
    ON audit_logs (chain_seq)
    WHERE chain_seq IS NOT NULL;

ALTER TABLE organizations
    ADD COLUMN IF NOT EXISTS slug TEXT UNIQUE,
    ADD COLUMN IF NOT EXISTS public_summary TEXT,
    ADD COLUMN IF NOT EXISTS is_public_catalog BOOLEAN NOT NULL DEFAULT false;

ALTER TABLE courses
    ADD COLUMN IF NOT EXISTS slug TEXT,
    ADD COLUMN IF NOT EXISTS summary TEXT,
    ADD COLUMN IF NOT EXISTS is_public_catalog BOOLEAN NOT NULL DEFAULT false;

CREATE TABLE IF NOT EXISTS honeypot_credentials (
    id UUID PRIMARY KEY,
    decoy_username TEXT NOT NULL UNIQUE,
    decoy_api_token TEXT NOT NULL UNIQUE,
    note TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- PostgreSQL Row-Level Security (RLS) tenant isolation policies
ALTER TABLE courses ENABLE ROW LEVEL SECURITY;
ALTER TABLE courses FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS courses_tenant_isolation ON courses;
CREATE POLICY courses_tenant_isolation ON courses
    USING (organization_id = NULLIF(current_setting('stt_be.current_org_id', true), '')::uuid);

ALTER TABLE classes ENABLE ROW LEVEL SECURITY;
ALTER TABLE classes FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS classes_tenant_isolation ON classes;
CREATE POLICY classes_tenant_isolation ON classes
    USING (organization_id = NULLIF(current_setting('stt_be.current_org_id', true), '')::uuid);

ALTER TABLE enrollments ENABLE ROW LEVEL SECURITY;
ALTER TABLE enrollments FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS enrollments_tenant_isolation ON enrollments;
CREATE POLICY enrollments_tenant_isolation ON enrollments
    USING (organization_id = NULLIF(current_setting('stt_be.current_org_id', true), '')::uuid);

ALTER TABLE channels ENABLE ROW LEVEL SECURITY;
ALTER TABLE channels FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS channels_tenant_isolation ON channels;
CREATE POLICY channels_tenant_isolation ON channels
    USING (organization_id = NULLIF(current_setting('stt_be.current_org_id', true), '')::uuid);

ALTER TABLE messages ENABLE ROW LEVEL SECURITY;
ALTER TABLE messages FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS messages_tenant_isolation ON messages;
CREATE POLICY messages_tenant_isolation ON messages
    USING (organization_id = NULLIF(current_setting('stt_be.current_org_id', true), '')::uuid);

ALTER TABLE media_assets ENABLE ROW LEVEL SECURITY;
ALTER TABLE media_assets FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS media_assets_tenant_isolation ON media_assets;
CREATE POLICY media_assets_tenant_isolation ON media_assets
    USING (organization_id = NULLIF(current_setting('stt_be.current_org_id', true), '')::uuid);

ALTER TABLE guardian_links ENABLE ROW LEVEL SECURITY;
ALTER TABLE guardian_links FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS guardian_links_tenant_isolation ON guardian_links;
CREATE POLICY guardian_links_tenant_isolation ON guardian_links
    USING (organization_id = NULLIF(current_setting('stt_be.current_org_id', true), '')::uuid);

-- Least-privilege runtime DB role (no DROP, TRUNCATE, ALTER, or SUPERUSER)
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'stt_be_app_rw') THEN
        CREATE ROLE stt_be_app_rw NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION;
    END IF;
END
$$;

GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO stt_be_app_rw;
REVOKE DELETE, UPDATE ON audit_logs FROM stt_be_app_rw;
