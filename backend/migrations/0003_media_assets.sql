-- Author: ahura
-- Phase 3: Recorded Video (VOD) Assets & Transcoded Variants

CREATE TABLE IF NOT EXISTS assets (
    id UUID PRIMARY KEY,
    organization_id UUID NOT NULL REFERENCES organizations(id),
    owner_user_id UUID NOT NULL REFERENCES users(id),
    class_id UUID,
    filename TEXT NOT NULL CHECK (char_length(trim(filename)) BETWEEN 1 AND 255),
    declared_mime TEXT NOT NULL,
    declared_size_bytes BIGINT NOT NULL CHECK (declared_size_bytes > 0),
    reserved_quota_bytes BIGINT NOT NULL CHECK (reserved_quota_bytes >= 0),
    expected_sha256 TEXT NOT NULL,
    raw_object_key TEXT NOT NULL,
    upload_id TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN (
        'created', 'uploading', 'inspecting', 'queued',
        'processing', 'ready', 'failed', 'rejected', 'deleted'
    )),
    pipeline_version INTEGER NOT NULL DEFAULT 1 CHECK (pipeline_version > 0),
    published_prefix TEXT,
    rejection_code TEXT,
    expires_upload_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (organization_id, id),
    FOREIGN KEY (organization_id, class_id)
        REFERENCES classes (organization_id, id)
);

CREATE INDEX IF NOT EXISTS idx_assets_org_status
    ON assets (organization_id, status, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_assets_abandoned
    ON assets (expires_upload_at)
    WHERE status IN ('created', 'uploading');

CREATE TABLE IF NOT EXISTS asset_variants (
    id UUID PRIMARY KEY,
    asset_id UUID NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    variant_kind TEXT NOT NULL,
    object_key TEXT NOT NULL,
    metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (asset_id, variant_kind)
);
