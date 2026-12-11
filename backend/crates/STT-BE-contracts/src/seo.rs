// Author: ahura
use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct HreflangAlternateDto {
    pub hreflang: String,
    pub href: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SeoPayloadDto {
    pub title: String,
    pub meta_description: String,
    pub canonical_url: String,
    pub robots: String,
    pub hreflang_alternates: Vec<HreflangAlternateDto>,
    pub open_graph: BTreeMap<String, String>,
    pub twitter_card: BTreeMap<String, String>,
    pub json_ld_graph: Value,
    pub geo_citation_summary: String,
    pub geo_key_facts: Vec<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateCatalogSeoRequest {
    pub slug: String,
    pub summary: String,
    pub is_public_catalog: bool,
}
