-- Compatibility & Seed Script for Local/Dev PostgreSQL
-- 1. Ensures media_assets exists before 0005_fortress_security.sql runs RLS policies.
CREATE TABLE IF NOT EXISTS media_assets (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    organization_id UUID NOT NULL REFERENCES organizations(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- 2. Seeds test organization, accounts (password: Admin@123456), courses, classes & channel.
INSERT INTO organizations (id, name, status, storage_quota_bytes, max_video_height, audit_retention_days, p2p_enabled)
VALUES
    ('a0000000-0000-0000-0000-000000000101', 'دبیرستان سپهر (محیط عملیاتی)', 'active', 10737418240, 1080, 365, false),
    ('a0000000-0000-0000-0000-000000000103', 'آموزشگاه سپهر (محیط عملیاتی)', 'active', 10737418240, 1080, 365, false)
ON CONFLICT (id) DO NOTHING;

INSERT INTO users (id, display_name, status)
VALUES
    ('b0000000-0000-0000-0000-000000000001', 'مهندس سپهر (مدیر ارشد)', 'active'),
    ('b0000000-0000-0000-0000-000000000002', 'استاد مریم حسینی (دبیر)', 'active'),
    ('b0000000-0000-0000-0000-000000000003', 'امیرحسین رضایی (دانش‌آموز)', 'active'),
    ('b0000000-0000-0000-0000-000000000004', 'رضا رضایی (ولی دانش‌آموز)', 'active')
ON CONFLICT (id) DO NOTHING;

INSERT INTO user_identities (id, user_id, provider, subject, password_phc)
VALUES
    ('d0000000-0000-0000-0000-000000000001', 'b0000000-0000-0000-0000-000000000001', 'password', 'admin@sepehr.ir', '$argon2id$v=19$m=19456,t=2,p=1$GtlUNRPDZUqyAsN2dX6l1A$2065tqPfz0pvc9aHUFFpRo2BVCRGyU/yKV4L2b9mH8s'),
    ('d0000000-0000-0000-0000-000000000002', 'b0000000-0000-0000-0000-000000000002', 'password', 'teacher@sepehr.ir', '$argon2id$v=19$m=19456,t=2,p=1$GtlUNRPDZUqyAsN2dX6l1A$2065tqPfz0pvc9aHUFFpRo2BVCRGyU/yKV4L2b9mH8s'),
    ('d0000000-0000-0000-0000-000000000003', 'b0000000-0000-0000-0000-000000000003', 'password', 'student@sepehr.ir', '$argon2id$v=19$m=19456,t=2,p=1$GtlUNRPDZUqyAsN2dX6l1A$2065tqPfz0pvc9aHUFFpRo2BVCRGyU/yKV4L2b9mH8s'),
    ('d0000000-0000-0000-0000-000000000004', 'b0000000-0000-0000-0000-000000000004', 'password', 'parent@sepehr.ir', '$argon2id$v=19$m=19456,t=2,p=1$GtlUNRPDZUqyAsN2dX6l1A$2065tqPfz0pvc9aHUFFpRo2BVCRGyU/yKV4L2b9mH8s')
ON CONFLICT (provider, subject) DO NOTHING;

INSERT INTO memberships (id, organization_id, user_id, role, status)
VALUES
    ('e0000000-0000-0000-0000-000000000001', 'a0000000-0000-0000-0000-000000000101', 'b0000000-0000-0000-0000-000000000001', 'org_admin', 'active'),
    ('e0000000-0000-0000-0000-000000000002', 'a0000000-0000-0000-0000-000000000103', 'b0000000-0000-0000-0000-000000000001', 'org_admin', 'active'),
    ('e0000000-0000-0000-0000-000000000003', 'a0000000-0000-0000-0000-000000000101', 'b0000000-0000-0000-0000-000000000002', 'instructor', 'active'),
    ('e0000000-0000-0000-0000-000000000004', 'a0000000-0000-0000-0000-000000000101', 'b0000000-0000-0000-0000-000000000003', 'learner', 'active'),
    ('e0000000-0000-0000-0000-000000000005', 'a0000000-0000-0000-0000-000000000101', 'b0000000-0000-0000-0000-000000000004', 'guardian', 'active')
ON CONFLICT (organization_id, user_id, role) DO NOTHING;

INSERT INTO courses (id, organization_id, title, status)
VALUES
    ('f0000000-0000-0000-0000-000000000001', 'a0000000-0000-0000-0000-000000000101', 'حسابان و هندسه تحلیلی', 'active'),
    ('f0000000-0000-0000-0000-000000000002', 'a0000000-0000-0000-0000-000000000101', 'زیست‌شناسی و شیمی پیشرفته', 'active')
ON CONFLICT (id) DO NOTHING;

INSERT INTO classes (id, organization_id, course_id, title, instructor_user_id, status)
VALUES
    ('f1000000-0000-0000-0000-000000000001', 'a0000000-0000-0000-0000-000000000101', 'f0000000-0000-0000-0000-000000000001', 'کلاس ۱۲/۱ ریاضی (کنکور)', 'b0000000-0000-0000-0000-000000000002', 'active'),
    ('f1000000-0000-0000-0000-000000000002', 'a0000000-0000-0000-0000-000000000101', 'f0000000-0000-0000-0000-000000000002', 'کلاس ۱۱/۱ تجربی', 'b0000000-0000-0000-0000-000000000002', 'active')
ON CONFLICT (id) DO NOTHING;

INSERT INTO enrollments (id, organization_id, class_id, user_id, membership_id, status)
VALUES
    ('f2000000-0000-0000-0000-000000000001', 'a0000000-0000-0000-0000-000000000101', 'f1000000-0000-0000-0000-000000000001', 'b0000000-0000-0000-0000-000000000003', 'e0000000-0000-0000-0000-000000000004', 'active')
ON CONFLICT (class_id, user_id) DO NOTHING;

INSERT INTO channels (id, organization_id, class_id, name, visibility, last_seq)
VALUES
    ('c0000000-0000-0000-0000-000000000101', 'a0000000-0000-0000-0000-000000000101', NULL, 'کانال عمومی دبیرستان سپهر', 'org_public', 1)
ON CONFLICT (id) DO NOTHING;

INSERT INTO messages (id, organization_id, channel_id, seq, sender_id, body, version)
VALUES
    ('c1000000-0000-0000-0000-000000000001', 'a0000000-0000-0000-0000-000000000101', 'c0000000-0000-0000-0000-000000000101', 1, 'b0000000-0000-0000-0000-000000000001', 'به کانال رسمی دبیرستان سپهر خوش آمدید. این پیام مستقیماً از پایگاه داده PostgreSQL بارگذاری شده است.', 1)
ON CONFLICT (channel_id, seq) DO NOTHING;
