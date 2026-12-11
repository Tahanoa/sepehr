// Author: ahura
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use stt_be_domain::error::DomainError;
use url::Url;

use crate::error::InfraError;

/// Blocks loopback, RFC 1918 private networks, CGNAT, link-local, and cloud metadata IPs.
#[must_use]
pub fn is_forbidden_egress_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return is_forbidden_v4(mapped_v4);
            }
            is_forbidden_v6(v6)
        }
    }
}

const fn is_forbidden_v4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        // Shared CGNAT 100.64.0.0/10
        || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 64)
        // Cloud metadata 169.254.169.254 explicitly covered by link_local, plus 192.0.0.0/24
        || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
}

const fn is_forbidden_v6(ip: Ipv6Addr) -> bool {
    let segs = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        // Unique Local fc00::/7
        || (segs[0] & 0xfe00) == 0xfc00
        // Link-local fe80::/10
        || (segs[0] & 0xffc0) == 0xfe80
        // Documentation 2001:db8::/32
        || (segs[0] == 0x2001 && segs[1] == 0x0db8)
}

pub fn validate_outbound_https_url(raw: &str) -> Result<Url, InfraError> {
    let parsed =
        Url::parse(raw).map_err(|_| DomainError::InvalidInput("invalid outbound URL".into()))?;
    if parsed.scheme() != "https" {
        return Err(DomainError::InvalidInput("outbound URL must use https".into()).into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(
            DomainError::InvalidInput("outbound URL must not embed credentials".into()).into(),
        );
    }
    let Some(host) = parsed.host() else {
        return Err(DomainError::InvalidInput("outbound URL missing host".into()).into());
    };
    match host {
        url::Host::Ipv4(v4) if is_forbidden_v4(v4) => {
            return Err(DomainError::Forbidden("SSRF blocked private/metadata IPv4").into());
        }
        url::Host::Ipv6(v6) if is_forbidden_egress_ip(IpAddr::V6(v6)) => {
            return Err(DomainError::Forbidden("SSRF blocked private/metadata IPv6").into());
        }
        url::Host::Domain(d) => {
            let lower = d.to_ascii_lowercase();
            if lower == "localhost"
                || lower.ends_with(".local")
                || lower.ends_with(".internal")
                || lower == "metadata.google.internal"
            {
                return Err(DomainError::Forbidden("SSRF blocked internal hostname").into());
            }
        }
        _ => {}
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_metadata_loopback_private_and_allows_public_https() {
        assert!(validate_outbound_https_url("https://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_outbound_https_url("https://127.0.0.1:8080/hook").is_err());
        assert!(validate_outbound_https_url("https://10.0.0.5/internal").is_err());
        assert!(validate_outbound_https_url("https://[::1]/admin").is_err());
        assert!(validate_outbound_https_url("https://metadata.google.internal/v1").is_err());
        assert!(validate_outbound_https_url("http://example.com/insecure").is_err());
        assert!(validate_outbound_https_url("https://api.example.com/webhook").is_ok());
    }
}
