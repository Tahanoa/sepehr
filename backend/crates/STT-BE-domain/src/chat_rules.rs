// Author: ahura
use crate::error::DomainError;

pub const MAX_MESSAGE_BODY_CHARS: usize = 8_000;

/// Normalizes chat message text and escapes HTML meta-characters so stored content
/// can never execute raw script payloads (Blueprint Section 11 & 22).
pub fn sanitize_message_body(raw: &str) -> Result<String, DomainError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DomainError::InvalidInput(
            "message body cannot be empty".into(),
        ));
    }

    let mut cleaned = String::with_capacity(trimmed.len());
    let mut char_count = 0usize;

    for ch in trimmed.chars() {
        if ch.is_control() && ch != '\n' && ch != '\t' {
            continue;
        }
        char_count += 1;
        if char_count > MAX_MESSAGE_BODY_CHARS {
            return Err(DomainError::InvalidInput(
                "message body exceeds 8000 characters".into(),
            ));
        }
        match ch {
            '&' => cleaned.push_str("&amp;"),
            '<' => cleaned.push_str("&lt;"),
            '>' => cleaned.push_str("&gt;"),
            _ => cleaned.push(ch),
        }
    }

    if cleaned.trim().is_empty() {
        return Err(DomainError::InvalidInput(
            "message body cannot be empty".into(),
        ));
    }

    Ok(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_html_and_enforces_bounds() {
        let out = sanitize_message_body("  Hello <script>alert(1)</script> & friends\n")
            .expect("valid text");
        assert_eq!(
            out,
            "Hello &lt;script&gt;alert(1)&lt;/script&gt; &amp; friends"
        );

        assert!(sanitize_message_body("   \x00\x07 ").is_err());
        let too_long = "a".repeat(MAX_MESSAGE_BODY_CHARS + 1);
        assert!(sanitize_message_body(&too_long).is_err());
    }
}
