// Author: ahura
use axum::Json;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use stt_be_contracts::education::{
    ClassDto, CourseDto, CreateClassRequest, CreateCourseRequest, CreateEnrollmentRequest,
    CursorPage, EnrollmentDto, PaginationQuery,
};
use stt_be_domain::entities::{MembershipStatus, Role};
use stt_be_domain::error::DomainError;
use stt_be_domain::policy::{
    has_active_role, require_class_instructor_or_admin, require_org_admin, require_org_member,
};
use stt_be_infra::repos::education_chat::EnrollmentStatus;
use uuid::Uuid;

use crate::error::{ApiError, RequestId};
use crate::handlers::mappers::{class_to_dto, course_to_dto, enrollment_to_dto};
use crate::middleware::auth::AuthContext;
use crate::state::AppState;

/// Create a new course inside an organization.
#[utoipa::path(
    post,
    path = "/api/v1/organizations/{org_id}/courses",
    params(("org_id" = Uuid, Path, description = "Organization ID")),
    request_body = CreateCourseRequest,
    responses((status = 201, body = CourseDto))
)]
pub async fn create_course(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(org_id): Path<Uuid>,
    Json(req): Json<CreateCourseRequest>,
) -> Result<(StatusCode, Json<CourseDto>), ApiError> {
    require_org_admin(&auth.memberships, org_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let title = req.title.trim();
    if title.is_empty() || title.len() > 200 {
        return Err(ApiError::from_domain(
            DomainError::InvalidInput("course title must be between 1 and 200 characters".into()),
            request_id,
        ));
    }

    let course = state
        .edu_chat_repo
        .create_course(org_id, title)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok((StatusCode::CREATED, Json(course_to_dto(&course))))
}

/// List courses belonging to an organization using cursor-based pagination.
#[utoipa::path(
    get,
    path = "/api/v1/organizations/{org_id}/courses",
    params(
        ("org_id" = Uuid, Path, description = "Organization ID"),
        PaginationQuery
    ),
    responses((status = 200, body = CursorPage<CourseDto>))
)]
pub async fn list_courses(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(org_id): Path<Uuid>,
    Query(query): Query<PaginationQuery>,
) -> Result<Json<CursorPage<CourseDto>>, ApiError> {
    require_org_member(&auth.memberships, org_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let (items, next_cursor) = state
        .edu_chat_repo
        .list_courses_cursor(org_id, query.cursor, query.limit.unwrap_or(50))
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok(Json(CursorPage {
        items: items.iter().map(course_to_dto).collect(),
        next_cursor,
    }))
}

/// Create a class section under an existing organization course.
#[utoipa::path(
    post,
    path = "/api/v1/organizations/{org_id}/classes",
    params(("org_id" = Uuid, Path, description = "Organization ID")),
    request_body = CreateClassRequest,
    responses((status = 201, body = ClassDto))
)]
pub async fn create_class(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(org_id): Path<Uuid>,
    Json(req): Json<CreateClassRequest>,
) -> Result<(StatusCode, Json<ClassDto>), ApiError> {
    require_org_admin(&auth.memberships, org_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let title = req.title.trim();
    if title.is_empty() || title.len() > 200 {
        return Err(ApiError::from_domain(
            DomainError::InvalidInput("class title must be between 1 and 200 characters".into()),
            request_id,
        ));
    }

    if state
        .edu_chat_repo
        .get_course(org_id, req.course_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .is_none()
    {
        return Err(ApiError::from_domain(
            DomainError::NotFound("course"),
            request_id,
        ));
    }

    if let Some(instr_id) = req.instructor_user_id {
        let valid_instr = state
            .repo
            .find_user_membership_in_org(org_id, instr_id, Some(Role::Instructor))
            .await
            .map_err(|e| ApiError::from_infra(e, request_id))?
            .is_some_and(|m| m.status == MembershipStatus::Active);
        let valid_admin = state
            .repo
            .find_user_membership_in_org(org_id, instr_id, Some(Role::OrgAdmin))
            .await
            .map_err(|e| ApiError::from_infra(e, request_id))?
            .is_some_and(|m| m.status == MembershipStatus::Active);

        if !valid_instr && !valid_admin {
            return Err(ApiError::from_domain(
                DomainError::InvalidInput(
                    "assigned instructor must hold active instructor or admin membership in org"
                        .into(),
                ),
                request_id,
            ));
        }
    }

    let created = state
        .edu_chat_repo
        .create_class(org_id, req.course_id, title, req.instructor_user_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok((StatusCode::CREATED, Json(class_to_dto(&created))))
}

/// List classes belonging to an organization using cursor-based pagination.
#[utoipa::path(
    get,
    path = "/api/v1/organizations/{org_id}/classes",
    params(
        ("org_id" = Uuid, Path, description = "Organization ID"),
        PaginationQuery
    ),
    responses((status = 200, body = CursorPage<ClassDto>))
)]
pub async fn list_classes(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(org_id): Path<Uuid>,
    Query(query): Query<PaginationQuery>,
) -> Result<Json<CursorPage<ClassDto>>, ApiError> {
    require_org_member(&auth.memberships, org_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let (items, next_cursor) = state
        .edu_chat_repo
        .list_classes_cursor(org_id, query.cursor, query.limit.unwrap_or(50))
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok(Json(CursorPage {
        items: items.iter().map(class_to_dto).collect(),
        next_cursor,
    }))
}

/// Enroll an active tenant member into a class.
#[utoipa::path(
    post,
    path = "/api/v1/organizations/{org_id}/classes/{class_id}/enrollments",
    params(
        ("org_id" = Uuid, Path, description = "Organization ID"),
        ("class_id" = Uuid, Path, description = "Class ID")
    ),
    request_body = CreateEnrollmentRequest,
    responses((status = 201, body = EnrollmentDto))
)]
pub async fn create_enrollment(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path((org_id, class_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<CreateEnrollmentRequest>,
) -> Result<(StatusCode, Json<EnrollmentDto>), ApiError> {
    let cls = state
        .edu_chat_repo
        .get_class(org_id, class_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("class"), request_id))?;

    let is_assigned_instructor = cls.instructor_user_id == Some(auth.user.id);
    if !has_active_role(&auth.memberships, org_id, Role::OrgAdmin) {
        require_class_instructor_or_admin(&auth.memberships, org_id, is_assigned_instructor)
            .map_err(|e| ApiError::from_domain(e, request_id))?;
    }

    let membership = state
        .repo
        .find_user_membership_in_org(org_id, req.user_id, None)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .filter(|m| m.status == MembershipStatus::Active)
        .ok_or_else(|| {
            ApiError::from_domain(
                DomainError::InvalidInput("target user must have active membership in org".into()),
                request_id,
            )
        })?;

    let enrollment = state
        .edu_chat_repo
        .upsert_enrollment(
            org_id,
            class_id,
            req.user_id,
            membership.id,
            EnrollmentStatus::Active,
        )
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok((StatusCode::CREATED, Json(enrollment_to_dto(&enrollment))))
}
