// Author: ahura
use uuid::Uuid;

use crate::entities::{GuardianLink, GuardianLinkStatus, Membership, MembershipStatus, Role};
use crate::error::DomainError;

#[must_use]
pub fn has_active_role(memberships: &[Membership], org_id: Uuid, role: Role) -> bool {
    memberships.iter().any(|m| {
        m.organization_id == org_id && m.role == role && m.status == MembershipStatus::Active
    })
}

#[must_use]
pub fn is_platform_operator(memberships: &[Membership]) -> bool {
    memberships
        .iter()
        .any(|m| m.role == Role::PlatformOperator && m.status == MembershipStatus::Active)
}

pub fn require_org_member(memberships: &[Membership], org_id: Uuid) -> Result<(), DomainError> {
    let is_member = memberships
        .iter()
        .any(|m| m.organization_id == org_id && m.status == MembershipStatus::Active);

    if is_member || is_platform_operator(memberships) {
        return Ok(());
    }
    Err(DomainError::Forbidden("organization membership required"))
}

pub fn require_org_admin(memberships: &[Membership], org_id: Uuid) -> Result<(), DomainError> {
    if has_active_role(memberships, org_id, Role::OrgAdmin) || is_platform_operator(memberships) {
        return Ok(());
    }
    Err(DomainError::Forbidden("organization admin role required"))
}

/// Enforces Blueprint Section 07: Instructor role alone cannot access arbitrary classes;
/// both active organization membership and explicit class assignment are required.
pub fn require_class_instructor_or_admin(
    memberships: &[Membership],
    org_id: Uuid,
    is_assigned_to_class: bool,
) -> Result<(), DomainError> {
    if has_active_role(memberships, org_id, Role::OrgAdmin) || is_platform_operator(memberships) {
        return Ok(());
    }
    if has_active_role(memberships, org_id, Role::Instructor) && is_assigned_to_class {
        return Ok(());
    }
    Err(DomainError::Forbidden(
        "class assignment or organization admin role required",
    ))
}

pub fn require_class_learner_access(
    memberships: &[Membership],
    org_id: Uuid,
    is_enrolled_active: bool,
    is_course_active: bool,
) -> Result<(), DomainError> {
    if has_active_role(memberships, org_id, Role::OrgAdmin) || is_platform_operator(memberships) {
        return Ok(());
    }
    if has_active_role(memberships, org_id, Role::Learner) && is_enrolled_active && is_course_active
    {
        return Ok(());
    }
    Err(DomainError::Forbidden(
        "active class enrollment and active course required",
    ))
}

pub fn require_guardian_access(
    memberships: &[Membership],
    org_id: Uuid,
    link: Option<&GuardianLink>,
    target_learner_id: Uuid,
) -> Result<(), DomainError> {
    if !has_active_role(memberships, org_id, Role::Guardian) {
        return Err(DomainError::Forbidden("active guardian role required"));
    }

    let Some(link) = link else {
        return Err(DomainError::Forbidden("guardian link not found"));
    };

    if link.organization_id != org_id || link.learner_user_id != target_learner_id {
        return Err(DomainError::Forbidden("guardian link tenant mismatch"));
    }

    if link.status != GuardianLinkStatus::Active {
        return Err(DomainError::Forbidden("guardian link is not active"));
    }

    Ok(())
}

/// Returns true whenever a membership change revokes access or lowers privilege,
/// requiring immediate server-side invalidation of all user sessions.
#[must_use]
pub fn requires_session_revocation(
    old_role: Role,
    old_status: MembershipStatus,
    new_role: Role,
    new_status: MembershipStatus,
) -> bool {
    if old_status == MembershipStatus::Active && new_status != MembershipStatus::Active {
        return true;
    }
    new_role.privilege_rank() < old_role.privilege_rank()
        || (old_role != new_role
            && matches!(
                old_role,
                Role::OrgAdmin | Role::PlatformOperator | Role::Instructor
            ))
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;
    use crate::ids::new_id;

    fn membership(org_id: Uuid, user_id: Uuid, role: Role, status: MembershipStatus) -> Membership {
        Membership {
            id: new_id(),
            organization_id: org_id,
            user_id,
            role,
            status,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn instructor_requires_class_assignment_and_tenant_match() {
        let org_a = new_id();
        let org_b = new_id();
        let user = new_id();
        let m = vec![membership(
            org_a,
            user,
            Role::Instructor,
            MembershipStatus::Active,
        )];

        assert!(require_class_instructor_or_admin(&m, org_a, true).is_ok());
        assert_eq!(
            require_class_instructor_or_admin(&m, org_a, false),
            Err(DomainError::Forbidden(
                "class assignment or organization admin role required"
            ))
        );
        assert_eq!(
            require_class_instructor_or_admin(&m, org_b, true),
            Err(DomainError::Forbidden(
                "class assignment or organization admin role required"
            ))
        );
    }

    #[test]
    fn guardian_requires_active_link_in_same_org() {
        let org_a = new_id();
        let org_b = new_id();
        let guardian = new_id();
        let learner = new_id();
        let m = vec![membership(
            org_a,
            guardian,
            Role::Guardian,
            MembershipStatus::Active,
        )];

        let pending_link = GuardianLink {
            id: new_id(),
            organization_id: org_a,
            guardian_user_id: guardian,
            learner_user_id: learner,
            status: GuardianLinkStatus::Pending,
            updated_at: Utc::now(),
        };
        assert!(require_guardian_access(&m, org_a, Some(&pending_link), learner).is_err());

        let active_link_other_org = GuardianLink {
            organization_id: org_b,
            status: GuardianLinkStatus::Active,
            ..pending_link.clone()
        };
        assert!(require_guardian_access(&m, org_a, Some(&active_link_other_org), learner).is_err());

        let active_link = GuardianLink {
            organization_id: org_a,
            status: GuardianLinkStatus::Active,
            ..pending_link
        };
        assert!(require_guardian_access(&m, org_a, Some(&active_link), learner).is_ok());
    }

    #[test]
    fn learner_and_role_downgrade_policies() {
        let org = new_id();
        let user = new_id();
        let m = vec![membership(
            org,
            user,
            Role::Learner,
            MembershipStatus::Active,
        )];

        assert!(require_class_learner_access(&m, org, true, true).is_ok());
        assert!(require_class_learner_access(&m, org, false, true).is_err());
        assert!(require_class_learner_access(&m, org, true, false).is_err());
        assert!(require_org_admin(&m, org).is_err());

        assert!(requires_session_revocation(
            Role::OrgAdmin,
            MembershipStatus::Active,
            Role::Learner,
            MembershipStatus::Active,
        ));
        assert!(requires_session_revocation(
            Role::Learner,
            MembershipStatus::Active,
            Role::Learner,
            MembershipStatus::Revoked,
        ));
        assert!(!requires_session_revocation(
            Role::Learner,
            MembershipStatus::Active,
            Role::Instructor,
            MembershipStatus::Active,
        ));
    }
}
