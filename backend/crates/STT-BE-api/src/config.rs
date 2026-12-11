// Author: ahura
use url::Url;

#[derive(Debug, Clone)]
pub struct SecurityConfig {
    pub cookie_secure: bool,
    pub allowed_origins: Vec<String>,
    pub session_ttl_hours: i64,
    pub login_rate_limit_max: u32,
    pub login_rate_limit_window_secs: i64,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            cookie_secure: true,
            allowed_origins: vec!["https://stt-be.local".to_owned()],
            session_ttl_hours: 24 * 7,
            login_rate_limit_max: 10,
            login_rate_limit_window_secs: 60,
        }
    }
}

impl SecurityConfig {
    #[must_use]
    pub fn session_cookie_name(&self) -> &'static str {
        if self.cookie_secure {
            "__Host-stt_be_sid"
        } else {
            "stt_be_sid"
        }
    }

    #[must_use]
    pub fn is_origin_allowed(&self, origin: &str) -> bool {
        let Ok(parsed) = Url::parse(origin) else {
            return false;
        };
        let canonical = format!(
            "{}://{}{}",
            parsed.scheme(),
            parsed.host_str().unwrap_or_default(),
            parsed.port().map(|p| format!(":{p}")).unwrap_or_default()
        );
        self.allowed_origins
            .iter()
            .any(|allowed| allowed == &canonical)
    }
}
