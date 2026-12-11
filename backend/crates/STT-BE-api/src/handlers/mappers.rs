// Author: ahura
use stt_be_contracts::auth::{
    GuardianLinkDto, GuardianLinkStatusDto, LearnerGuardianSummaryDto, MembershipDto,
    MembershipStatusDto, OrgDto, RoleDto, UserDto, UserStatusDto,
};
use stt_be_contracts::chat::{ChannelDto, ChannelVisibilityDto, MessageDto, ReadReceiptDto};
use stt_be_contracts::education::{ClassDto, CourseDto, EnrollmentDto, EnrollmentStatusDto};
use stt_be_contracts::media::{AssetDto, AssetStatusDto, JobStatusDto, JobStatusStateDto};
use stt_be_domain::entities::{
    GuardianLink, GuardianLinkStatus, Membership, MembershipStatus, Organization, Role, User,
    UserStatus,
};
use stt_be_domain::media_fsm::AssetState;
use stt_be_infra::queue::{JobRecord, JobStatus};
use stt_be_infra::repos::education_chat::{
    ChannelRecord, ChannelVisibility, ClassRecord, CourseRecord, EnrollmentRecord,
    EnrollmentStatus, MessageRecord, ReadReceiptRecord,
};
use stt_be_infra::repos::identity::LearnerGuardianSummary;
use stt_be_infra::repos::media::AssetRecord;

#[must_use]
pub const fn role_to_dto(role: Role) -> RoleDto {
    match role {
        Role::OrgAdmin => RoleDto::OrgAdmin,
        Role::Instructor => RoleDto::Instructor,
        Role::Learner => RoleDto::Learner,
        Role::Guardian => RoleDto::Guardian,
        Role::PlatformOperator => RoleDto::PlatformOperator,
    }
}

#[must_use]
pub const fn dto_to_role(dto: RoleDto) -> Role {
    match dto {
        RoleDto::OrgAdmin => Role::OrgAdmin,
        RoleDto::Instructor => Role::Instructor,
        RoleDto::Learner => Role::Learner,
        RoleDto::Guardian => Role::Guardian,
        RoleDto::PlatformOperator => Role::PlatformOperator,
    }
}

#[must_use]
pub const fn membership_status_to_dto(status: MembershipStatus) -> MembershipStatusDto {
    match status {
        MembershipStatus::Active => MembershipStatusDto::Active,
        MembershipStatus::Suspended => MembershipStatusDto::Suspended,
        MembershipStatus::Revoked => MembershipStatusDto::Revoked,
    }
}

#[must_use]
pub const fn dto_to_membership_status(dto: MembershipStatusDto) -> MembershipStatus {
    match dto {
        MembershipStatusDto::Active => MembershipStatus::Active,
        MembershipStatusDto::Suspended => MembershipStatus::Suspended,
        MembershipStatusDto::Revoked => MembershipStatus::Revoked,
    }
}

#[must_use]
pub const fn guardian_status_to_dto(status: GuardianLinkStatus) -> GuardianLinkStatusDto {
    match status {
        GuardianLinkStatus::Pending => GuardianLinkStatusDto::Pending,
        GuardianLinkStatus::Active => GuardianLinkStatusDto::Active,
        GuardianLinkStatus::Revoked => GuardianLinkStatusDto::Revoked,
    }
}

#[must_use]
pub const fn dto_to_guardian_status(dto: GuardianLinkStatusDto) -> GuardianLinkStatus {
    match dto {
        GuardianLinkStatusDto::Pending => GuardianLinkStatus::Pending,
        GuardianLinkStatusDto::Active => GuardianLinkStatus::Active,
        GuardianLinkStatusDto::Revoked => GuardianLinkStatus::Revoked,
    }
}

#[must_use]
pub fn user_to_dto(user: &User) -> UserDto {
    UserDto {
        id: user.id,
        display_name: user.display_name.clone(),
        status: match user.status {
            UserStatus::Active => UserStatusDto::Active,
            UserStatus::Suspended => UserStatusDto::Suspended,
            UserStatus::Deleted => UserStatusDto::Deleted,
        },
    }
}

#[must_use]
pub fn membership_to_dto(m: &Membership) -> MembershipDto {
    MembershipDto {
        id: m.id,
        organization_id: m.organization_id,
        user_id: m.user_id,
        role: role_to_dto(m.role),
        status: membership_status_to_dto(m.status),
        created_at: m.created_at,
    }
}

#[must_use]
pub fn org_to_dto(org: &Organization) -> OrgDto {
    OrgDto {
        id: org.id,
        name: org.name.clone(),
        status: org.status.clone(),
        storage_quota_bytes: org.storage_quota_bytes,
        used_quota_bytes: org.used_quota_bytes,
        max_video_height: org.max_video_height,
        audit_retention_days: org.audit_retention_days,
        p2p_enabled: org.p2p_enabled,
        created_at: org.created_at,
    }
}

#[must_use]
pub fn guardian_link_to_dto(link: &GuardianLink) -> GuardianLinkDto {
    GuardianLinkDto {
        id: link.id,
        organization_id: link.organization_id,
        guardian_user_id: link.guardian_user_id,
        learner_user_id: link.learner_user_id,
        status: guardian_status_to_dto(link.status),
        updated_at: link.updated_at,
    }
}

#[must_use]
pub fn summary_to_dto(summary: LearnerGuardianSummary) -> LearnerGuardianSummaryDto {
    LearnerGuardianSummaryDto {
        organization_id: summary.organization_id,
        learner_id: summary.learner_id,
        display_name: summary.display_name,
        active_course_count: summary.active_course_count,
        active_class_titles: summary.active_class_titles,
    }
}

#[must_use]
pub fn course_to_dto(c: &CourseRecord) -> CourseDto {
    CourseDto {
        id: c.id,
        organization_id: c.organization_id,
        title: c.title.clone(),
        status: c.status.clone(),
        created_at: c.created_at,
    }
}

#[must_use]
pub fn class_to_dto(c: &ClassRecord) -> ClassDto {
    ClassDto {
        id: c.id,
        organization_id: c.organization_id,
        course_id: c.course_id,
        title: c.title.clone(),
        instructor_user_id: c.instructor_user_id,
        status: c.status.clone(),
        created_at: c.created_at,
    }
}

#[must_use]
pub fn enrollment_to_dto(e: &EnrollmentRecord) -> EnrollmentDto {
    EnrollmentDto {
        id: e.id,
        organization_id: e.organization_id,
        class_id: e.class_id,
        user_id: e.user_id,
        membership_id: e.membership_id,
        status: match e.status {
            EnrollmentStatus::Active => EnrollmentStatusDto::Active,
            EnrollmentStatus::Completed => EnrollmentStatusDto::Completed,
            EnrollmentStatus::Suspended => EnrollmentStatusDto::Suspended,
            EnrollmentStatus::Revoked => EnrollmentStatusDto::Revoked,
        },
        created_at: e.created_at,
    }
}

#[must_use]
pub const fn dto_to_channel_visibility(dto: ChannelVisibilityDto) -> ChannelVisibility {
    match dto {
        ChannelVisibilityDto::Private => ChannelVisibility::Private,
        ChannelVisibilityDto::ClassScoped => ChannelVisibility::ClassScoped,
        ChannelVisibilityDto::OrgPublic => ChannelVisibility::OrgPublic,
    }
}

#[must_use]
pub const fn channel_visibility_to_dto(v: ChannelVisibility) -> ChannelVisibilityDto {
    match v {
        ChannelVisibility::Private => ChannelVisibilityDto::Private,
        ChannelVisibility::ClassScoped => ChannelVisibilityDto::ClassScoped,
        ChannelVisibility::OrgPublic => ChannelVisibilityDto::OrgPublic,
    }
}

#[must_use]
pub fn channel_to_dto(c: &ChannelRecord) -> ChannelDto {
    ChannelDto {
        id: c.id,
        organization_id: c.organization_id,
        class_id: c.class_id,
        name: c.name.clone(),
        visibility: channel_visibility_to_dto(c.visibility),
        last_seq: c.last_seq,
    }
}

#[must_use]
pub fn message_to_dto(m: &MessageRecord) -> MessageDto {
    MessageDto {
        id: m.id,
        channel_id: m.channel_id,
        seq: m.seq,
        sender_id: m.sender_id,
        body: m.body.clone(),
        attachment_asset_id: m.attachment_asset_id,
        version: m.version,
        deleted: m.deleted_at.is_some(),
        created_at: m.created_at,
        edited_at: m.edited_at,
    }
}

#[must_use]
pub fn receipt_to_dto(r: &ReadReceiptRecord) -> ReadReceiptDto {
    ReadReceiptDto {
        channel_id: r.channel_id,
        user_id: r.user_id,
        last_read_seq: r.last_read_seq,
        updated_at: r.updated_at,
    }
}

#[must_use]
pub const fn asset_state_to_dto(s: AssetState) -> AssetStatusDto {
    match s {
        AssetState::Created => AssetStatusDto::Created,
        AssetState::Uploading => AssetStatusDto::Uploading,
        AssetState::Inspecting => AssetStatusDto::Inspecting,
        AssetState::Queued => AssetStatusDto::Queued,
        AssetState::Processing => AssetStatusDto::Processing,
        AssetState::Ready => AssetStatusDto::Ready,
        AssetState::Failed => AssetStatusDto::Failed,
        AssetState::Rejected => AssetStatusDto::Rejected,
        AssetState::Deleted => AssetStatusDto::Deleted,
    }
}

#[must_use]
pub fn asset_to_dto(a: &AssetRecord) -> AssetDto {
    AssetDto {
        id: a.id,
        organization_id: a.organization_id,
        class_id: a.class_id,
        owner_user_id: a.owner_user_id,
        filename: a.filename.clone(),
        declared_size_bytes: a.declared_size_bytes,
        status: asset_state_to_dto(a.status),
        pipeline_version: a.pipeline_version,
        rejection_code: a.rejection_code.clone(),
        created_at: a.created_at,
        updated_at: a.updated_at,
    }
}

#[must_use]
pub fn job_to_dto(job: &JobRecord) -> JobStatusDto {
    JobStatusDto {
        id: job.id,
        queue: job.queue.as_str().to_owned(),
        status: match job.status {
            JobStatus::Queued => JobStatusStateDto::Queued,
            JobStatus::Leased => JobStatusStateDto::Leased,
            JobStatus::Succeeded => JobStatusStateDto::Succeeded,
            JobStatus::DeadLetter => JobStatusStateDto::DeadLetter,
        },
        attempt: job.attempt,
        progress_pct: job.progress_pct,
        error_code: job.last_error_code.clone(),
        updated_at: job.updated_at,
    }
}
