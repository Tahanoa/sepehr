// Author: ahura
use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde_json::json;
use stt_be_contracts::seo::{HreflangAlternateDto, SeoPayloadDto, UpdateCatalogSeoRequest};
use stt_be_domain::error::DomainError;
use stt_be_domain::policy::require_org_admin;
use stt_be_domain::validated::SafeSlug;
use uuid::Uuid;

use crate::error::{ApiError, RequestId};
use crate::middleware::auth::AuthContext;
use crate::state::AppState;

const PUBLIC_BASE_URL: &str = "https://stt-be.local";

fn calibrate_seo_title(raw_subject: &str) -> String {
    let base = format!("{} | STT-BE Educational Platform", raw_subject.trim());
    if (50..=60).contains(&base.chars().count()) {
        return base;
    }
    if base.chars().count() < 50 {
        let padded = format!("{} | STT-BE Verified Learning Catalog", raw_subject.trim());
        if padded.chars().count() <= 60 && padded.chars().count() >= 50 {
            return padded;
        }
        let mut s = padded;
        while s.chars().count() < 50 {
            s.push_str(" Hub");
        }
        return s.chars().take(60).collect();
    }
    let truncated: String = raw_subject.trim().chars().take(28).collect();
    let candidate = format!("{truncated} | STT-BE Learning Platform");
    candidate.chars().take(60).collect()
}

fn calibrate_meta_description(subject: &str, raw_summary: &str) -> String {
    let cleaned = raw_summary.trim();
    let seed = if cleaned.is_empty() {
        format!(
            "Explore {subject} on STT-BE with structured courses, low-bandwidth adaptive video lectures, interactive classes, and verified academic progress."
        )
    } else {
        format!(
            "{cleaned} Access {subject} on STT-BE with resilient adaptive streaming and structured curriculum."
        )
    };

    let count = seed.chars().count();
    if (150..=160).contains(&count) {
        return seed;
    }
    if count < 150 {
        let mut padded = seed;
        let filler = " Built for fast, reliable access across desktop and mobile networks.";
        padded.push_str(filler);
        let mut out: String = padded.chars().take(158).collect();
        while out.chars().count() < 150 {
            out.push('.');
        }
        return out;
    }
    let mut clipped: String = seed.chars().take(156).collect();
    clipped.push_str("...");
    clipped
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Serve robots.txt crawl rules for search engines and generative AI citation crawlers.
pub async fn robots_txt() -> impl IntoResponse {
    let body = format!(
        "User-agent: *\n\
Allow: /public/\n\
Allow: /api/v1/public/seo/\n\
Disallow: /api/v1/auth/\n\
Disallow: /api/v1/channels/\n\
Disallow: /api/v1/assets/\n\
Disallow: /api/v1/system/\n\
Disallow: /media/\n\
\n\
User-agent: Googlebot\n\
Allow: /public/\n\
\n\
User-agent: GPTBot\n\
Allow: /public/\n\
\n\
User-agent: Claude-Web\n\
Allow: /public/\n\
\n\
User-agent: PerplexityBot\n\
Allow: /public/\n\
\n\
Sitemap: {PUBLIC_BASE_URL}/sitemap.xml\n"
    );

    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=3600, stale-while-revalidate=86400"),
            ),
        ],
        body,
    )
}

/// Serve RFC 9116 security disclosure policy at /.well-known/security.txt.
pub async fn security_txt() -> impl IntoResponse {
    let body = format!(
        "Contact: mailto:security@stt-be.local\n\
Expires: 2027-12-31T23:59:59.000Z\n\
Preferred-Languages: en, fa\n\
Canonical: {PUBLIC_BASE_URL}/.well-known/security.txt\n"
    );

    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            ),
        ],
        body,
    )
}

/// Generate a dynamic XML 0.9 sitemap for opt-in public organizations and courses.
pub async fn sitemap_xml(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let orgs = state
        .repo
        .list_public_orgs_seo()
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;
    let courses = state
        .repo
        .list_public_courses_seo()
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );

    for org in &orgs {
        let loc = xml_escape(&format!("{PUBLIC_BASE_URL}/public/orgs/{}", org.slug));
        let lastmod = org.updated_at.format("%Y-%m-%d").to_string();
        xml.push_str(&format!(
            "  <url>\n    <loc>{loc}</loc>\n    <lastmod>{lastmod}</lastmod>\n    <changefreq>weekly</changefreq>\n    <priority>0.8</priority>\n  </url>\n"
        ));
    }

    for course in &courses {
        let oid = course.organization_id.unwrap_or_else(Uuid::nil);
        let loc = xml_escape(&format!(
            "{PUBLIC_BASE_URL}/public/orgs/{oid}/courses/{}",
            course.slug
        ));
        let lastmod = course.updated_at.format("%Y-%m-%d").to_string();
        xml.push_str(&format!(
            "  <url>\n    <loc>{loc}</loc>\n    <lastmod>{lastmod}</lastmod>\n    <changefreq>weekly</changefreq>\n    <priority>0.9</priority>\n  </url>\n"
        ));
    }

    xml.push_str("</urlset>\n");

    let etag_str = format!("\"{}\"", blake3::hash(xml.as_bytes()).to_hex());
    if let Some(inm) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        && inm.trim() == etag_str
    {
        let mut not_mod = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(ev) = HeaderValue::from_str(&etag_str) {
            not_mod.headers_mut().insert(header::ETAG, ev);
        }
        return Ok(not_mod);
    }

    let mut resp = (StatusCode::OK, xml).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300, stale-while-revalidate=3600"),
    );
    if let Ok(ev) = HeaderValue::from_str(&etag_str) {
        resp.headers_mut().insert(header::ETAG, ev);
    }
    Ok(resp)
}

/// Configure public catalog SEO slug, summary, and indexing visibility for an organization.
#[utoipa::path(
    put,
    path = "/api/v1/organizations/{org_id}/seo",
    params(("org_id" = Uuid, Path, description = "Organization ID")),
    request_body = UpdateCatalogSeoRequest,
    responses(
        (status = 200, body = SeoPayloadDto),
        (status = 403, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn update_org_seo(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path(org_id): Path<Uuid>,
    Json(req): Json<UpdateCatalogSeoRequest>,
) -> Result<Json<SeoPayloadDto>, ApiError> {
    require_org_admin(&auth.memberships, org_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let slug = SafeSlug::parse(&req.slug).map_err(|e| ApiError::from_domain(e, request_id))?;
    let summary = req.summary.trim();
    if summary.len() > 600 {
        return Err(ApiError::from_domain(
            DomainError::InvalidInput("SEO summary cannot exceed 600 characters".into()),
            request_id,
        ));
    }

    let entry = state
        .repo
        .upsert_org_catalog_seo(
            org_id,
            slug.as_str(),
            summary,
            req.is_public_catalog,
            Utc::now(),
        )
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok(Json(build_org_seo_payload(&entry)))
}

/// Configure public catalog SEO slug, summary, and indexing visibility for a course.
#[utoipa::path(
    put,
    path = "/api/v1/organizations/{org_id}/courses/{course_id}/seo",
    params(
        ("org_id" = Uuid, Path, description = "Organization ID"),
        ("course_id" = Uuid, Path, description = "Course ID")
    ),
    request_body = UpdateCatalogSeoRequest,
    responses(
        (status = 200, body = SeoPayloadDto),
        (status = 403, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn update_course_seo(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    Extension(auth): Extension<AuthContext>,
    Path((org_id, course_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<UpdateCatalogSeoRequest>,
) -> Result<Json<SeoPayloadDto>, ApiError> {
    require_org_admin(&auth.memberships, org_id)
        .map_err(|e| ApiError::from_domain(e, request_id))?;

    let slug = SafeSlug::parse(&req.slug).map_err(|e| ApiError::from_domain(e, request_id))?;
    let summary = req.summary.trim();
    if summary.len() > 600 {
        return Err(ApiError::from_domain(
            DomainError::InvalidInput("SEO summary cannot exceed 600 characters".into()),
            request_id,
        ));
    }

    let (courses, _) = state
        .edu_chat_repo
        .list_courses_cursor(org_id, None, 200)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;
    let course = courses
        .into_iter()
        .find(|c| c.id == course_id)
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("course"), request_id))?;

    let entry = state
        .repo
        .upsert_course_catalog_seo(
            org_id,
            course_id,
            &course.title,
            slug.as_str(),
            summary,
            req.is_public_catalog,
            Utc::now(),
        )
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?;

    Ok(Json(build_course_seo_payload(&entry)))
}

/// Fetch headless 100/100 SEO, OpenGraph, Schema.org JSON-LD, and GEO metadata for a public organization.
#[utoipa::path(
    get,
    path = "/api/v1/public/seo/organizations/{org_id}",
    params(("org_id" = Uuid, Path, description = "Organization ID")),
    responses(
        (status = 200, body = SeoPayloadDto),
        (status = 404, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn get_public_org_seo(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    headers: HeaderMap,
    Path(org_id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let entry = state
        .repo
        .get_public_org_seo(org_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("organization"), request_id))?;

    respond_with_cached_seo(build_org_seo_payload(&entry), &headers)
}

/// Fetch headless 100/100 SEO, OpenGraph, Schema.org JSON-LD, and GEO metadata for a public course.
#[utoipa::path(
    get,
    path = "/api/v1/public/seo/organizations/{org_id}/courses/{course_id}",
    params(
        ("org_id" = Uuid, Path, description = "Organization ID"),
        ("course_id" = Uuid, Path, description = "Course ID")
    ),
    responses(
        (status = 200, body = SeoPayloadDto),
        (status = 404, body = stt_be_contracts::error::ApiErrorEnvelope),
    )
)]
pub async fn get_public_course_seo(
    State(state): State<AppState>,
    Extension(RequestId(request_id)): Extension<RequestId>,
    headers: HeaderMap,
    Path((org_id, course_id)): Path<(Uuid, Uuid)>,
) -> Result<Response, ApiError> {
    let entry = state
        .repo
        .get_public_course_seo(org_id, course_id)
        .await
        .map_err(|e| ApiError::from_infra(e, request_id))?
        .ok_or_else(|| ApiError::from_domain(DomainError::NotFound("course"), request_id))?;

    respond_with_cached_seo(build_course_seo_payload(&entry), &headers)
}

fn respond_with_cached_seo(
    payload: SeoPayloadDto,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let body_bytes = serde_json::to_vec(&payload).unwrap_or_default();
    let etag_str = format!("\"{}\"", blake3::hash(&body_bytes).to_hex());
    if let Some(inm) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        && inm.trim() == etag_str
    {
        let mut not_mod = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(ev) = HeaderValue::from_str(&etag_str) {
            not_mod.headers_mut().insert(header::ETAG, ev);
        }
        return Ok(not_mod);
    }

    let mut resp = (StatusCode::OK, Json(payload)).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300, stale-while-revalidate=3600"),
    );
    if let Ok(ev) = HeaderValue::from_str(&etag_str) {
        resp.headers_mut().insert(header::ETAG, ev);
    }
    Ok(resp)
}

fn build_org_seo_payload(entry: &stt_be_infra::repos::identity::CatalogSeoEntry) -> SeoPayloadDto {
    let canonical = format!("{PUBLIC_BASE_URL}/public/orgs/{}", entry.slug);
    let title = calibrate_seo_title(&entry.name_or_title);
    let description = calibrate_meta_description(&entry.name_or_title, &entry.summary);

    let mut og = BTreeMap::new();
    og.insert("og:type".into(), "website".into());
    og.insert("og:title".into(), title.clone());
    og.insert("og:description".into(), description.clone());
    og.insert("og:url".into(), canonical.clone());
    og.insert("og:site_name".into(), "STT-BE".into());

    let mut tw = BTreeMap::new();
    tw.insert("twitter:card".into(), "summary_large_image".into());
    tw.insert("twitter:title".into(), title.clone());
    tw.insert("twitter:description".into(), description.clone());

    let json_ld = json!({
        "@context": "https://schema.org",
        "@graph": [
            {
                "@type": "EducationalOrganization",
                "@id": format!("{canonical}#organization"),
                "name": entry.name_or_title,
                "url": canonical,
                "description": description,
                "dateModified": entry.updated_at.to_rfc3339()
            },
            {
                "@type": "BreadcrumbList",
                "itemListElement": [
                    { "@type": "ListItem", "position": 1, "name": "Catalog", "item": format!("{PUBLIC_BASE_URL}/public") },
                    { "@type": "ListItem", "position": 2, "name": entry.name_or_title, "item": canonical }
                ]
            },
            {
                "@type": "FAQPage",
                "mainEntity": [
                    {
                        "@type": "Question",
                        "name": format!("How do learners access {} courses on low-bandwidth connections?", entry.name_or_title),
                        "acceptedAnswer": {
                            "@type": "Answer",
                            "text": "STT-BE delivers adaptive CMAF video down to 144p and a 48 kbps audio-only fallback stream with byte-range resume."
                        }
                    }
                ]
            }
        ]
    });

    SeoPayloadDto {
        title,
        meta_description: description.clone(),
        canonical_url: canonical.clone(),
        robots: "index, follow, max-snippet:-1, max-image-preview:large, max-video-preview:-1"
            .into(),
        hreflang_alternates: vec![
            HreflangAlternateDto {
                hreflang: "en".into(),
                href: canonical.clone(),
            },
            HreflangAlternateDto {
                hreflang: "fa-IR".into(),
                href: format!("{canonical}?lang=fa"),
            },
            HreflangAlternateDto {
                hreflang: "x-default".into(),
                href: canonical,
            },
        ],
        open_graph: og,
        twitter_card: tw,
        json_ld_graph: json_ld,
        geo_citation_summary: description,
        geo_key_facts: vec![
            format!("Organization: {}", entry.name_or_title),
            "Platform: STT-BE multi-tenant educational infrastructure".into(),
            "Streaming capability: 48 kbps audio fallback + 144p..1080p CMAF fMP4".into(),
        ],
        updated_at: entry.updated_at,
    }
}

fn build_course_seo_payload(
    entry: &stt_be_infra::repos::identity::CatalogSeoEntry,
) -> SeoPayloadDto {
    let oid = entry.organization_id.unwrap_or_else(Uuid::nil);
    let canonical = format!("{PUBLIC_BASE_URL}/public/orgs/{oid}/courses/{}", entry.slug);
    let title = calibrate_seo_title(&entry.name_or_title);
    let description = calibrate_meta_description(&entry.name_or_title, &entry.summary);

    let mut og = BTreeMap::new();
    og.insert("og:type".into(), "article".into());
    og.insert("og:title".into(), title.clone());
    og.insert("og:description".into(), description.clone());
    og.insert("og:url".into(), canonical.clone());
    og.insert("og:site_name".into(), "STT-BE".into());

    let mut tw = BTreeMap::new();
    tw.insert("twitter:card".into(), "summary_large_image".into());
    tw.insert("twitter:title".into(), title.clone());
    tw.insert("twitter:description".into(), description.clone());

    let json_ld = json!({
        "@context": "https://schema.org",
        "@graph": [
            {
                "@type": "Course",
                "@id": format!("{canonical}#course"),
                "name": entry.name_or_title,
                "description": description,
                "url": canonical,
                "provider": {
                    "@type": "EducationalOrganization",
                    "@id": format!("{PUBLIC_BASE_URL}/public/orgs/{oid}#organization")
                },
                "dateModified": entry.updated_at.to_rfc3339()
            },
            {
                "@type": "BreadcrumbList",
                "itemListElement": [
                    { "@type": "ListItem", "position": 1, "name": "Catalog", "item": format!("{PUBLIC_BASE_URL}/public") },
                    { "@type": "ListItem", "position": 2, "name": entry.name_or_title, "item": canonical }
                ]
            },
            {
                "@type": "FAQPage",
                "mainEntity": [
                    {
                        "@type": "Question",
                        "name": format!("What is covered in {}?", entry.name_or_title),
                        "acceptedAnswer": {
                            "@type": "Answer",
                            "text": description
                        }
                    }
                ]
            }
        ]
    });

    SeoPayloadDto {
        title,
        meta_description: description.clone(),
        canonical_url: canonical.clone(),
        robots: "index, follow, max-snippet:-1, max-image-preview:large, max-video-preview:-1"
            .into(),
        hreflang_alternates: vec![
            HreflangAlternateDto {
                hreflang: "en".into(),
                href: canonical.clone(),
            },
            HreflangAlternateDto {
                hreflang: "fa-IR".into(),
                href: format!("{canonical}?lang=fa"),
            },
            HreflangAlternateDto {
                hreflang: "x-default".into(),
                href: canonical,
            },
        ],
        open_graph: og,
        twitter_card: tw,
        json_ld_graph: json_ld,
        geo_citation_summary: description,
        geo_key_facts: vec![
            format!("Course: {}", entry.name_or_title),
            "Delivery: Adaptive HLS/CMAF with offline-resilient byte-range resume".into(),
        ],
        updated_at: entry.updated_at,
    }
}
