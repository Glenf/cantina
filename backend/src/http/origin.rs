use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::http::contract::Problem;

/// Configuration for the uniform HTTP/WebSocket host and same-origin guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginPolicy {
    /// Permits loopback (`localhost`, `127.0.0.1`, `[::1]`) origins during local dev/mock mode.
    pub allow_loopback_dev: bool,
    /// Additional explicitly trusted hostnames (from `CANTINA_ALLOWED_HOSTS`, lowercased).
    pub allowed_hosts: Arc<[String]>,
}

impl OriginPolicy {
    /// Creates an origin policy with optional extra allowed hostnames.
    #[must_use]
    pub fn new(allow_loopback_dev: bool, allowed_hosts: Vec<String>) -> Self {
        let normalized: Vec<String> = allowed_hosts
            .into_iter()
            .filter_map(|raw| {
                let trimmed = raw.trim().to_ascii_lowercase();
                (!trimmed.is_empty()).then_some(trimmed)
            })
            .collect();
        Self {
            allow_loopback_dev,
            allowed_hosts: Arc::from(normalized),
        }
    }
}

/// Tower middleware applied to all `/api/*` routes:
/// 1. Validates `Host` against local/LAN/configured hostnames to block DNS rebinding.
/// 2. Enforces same-origin rules on mutating methods and WebSocket upgrades.
/// 3. Converts Axum `405 Method Not Allowed` replies into RFC 9457 Problem Details while
///    preserving the `Allow` header.
pub async fn enforce_origin(
    State(policy): State<OriginPolicy>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    let is_api_path = path == "/api" || path.starts_with("/api/");

    if is_api_path {
        if !is_allowed_host(request.headers(), &policy) {
            return Problem::forbidden_origin("host header is not allowed").into_response();
        }
        if requires_origin_check(&request) && !is_allowed_origin(request.headers(), &policy) {
            return Problem::forbidden_origin("cross-origin requests are forbidden")
                .into_response();
        }
    }

    let method = request.method().clone();
    let path_owned = path.to_owned();
    let response = next.run(request).await;

    if is_api_path && response.status() == StatusCode::METHOD_NOT_ALLOWED {
        let allow_header = response.headers().get(header::ALLOW).cloned();
        let mut problem_response = Problem::method_not_allowed(format!(
            "method '{method}' is not allowed for '{path_owned}'"
        ))
        .into_response();
        if let Some(allow) = allow_header {
            problem_response.headers_mut().insert(header::ALLOW, allow);
        }
        return problem_response;
    }

    response
}

fn requires_origin_check(request: &Request) -> bool {
    let is_mutating = matches!(
        *request.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    let is_ws_route = request.uri().path() == "/api/ws";
    let is_ws_upgrade = request
        .headers()
        .get(header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));

    is_mutating || is_ws_route || is_ws_upgrade
}

/// Validates the `Host` header against loopback, IP literals, `.local` mDNS names, and configured
/// `allowed_hosts` to prevent DNS rebinding against the local appliance.
#[must_use]
pub fn is_allowed_host(headers: &HeaderMap, policy: &OriginPolicy) -> bool {
    let Some(raw_host) = headers.get(header::HOST) else {
        return true;
    };
    let Ok(authority) = raw_host.to_str() else {
        return false;
    };
    let Some(host) = extract_authority_host(authority) else {
        return false;
    };

    if host.eq_ignore_ascii_case("localhost") || host.parse::<IpAddr>().is_ok() {
        return true;
    }

    let lower = host.to_ascii_lowercase();
    if is_valid_mdns_local(&lower) {
        return true;
    }

    policy.allowed_hosts.iter().any(|allowed| allowed == &lower)
}

/// Checks `Sec-Fetch-Site` and `Origin` against a validated `Host` (plus loopback in dev/mock mode).
#[must_use]
pub fn is_allowed_origin(headers: &HeaderMap, policy: &OriginPolicy) -> bool {
    if let Some(fetch_site) = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
        && fetch_site.eq_ignore_ascii_case("cross-site")
    {
        return false;
    }

    if !is_allowed_host(headers, policy) {
        return false;
    }

    // Non-browser LAN callers (curl, Home Assistant, scripts) do not send an Origin header.
    let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    else {
        return true;
    };

    let Some(origin_authority) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    if origin_authority.is_empty() || origin_authority.contains('/') {
        return false;
    }

    if let Some(host) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        && origin_authority.eq_ignore_ascii_case(host)
    {
        return true;
    }

    policy.allow_loopback_dev && is_loopback_authority(origin_authority)
}

fn extract_authority_host(authority: &str) -> Option<&str> {
    if authority.is_empty() || authority.contains('/') || authority.contains('@') {
        return None;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let (ipv6_host, after_bracket) = rest.split_once(']')?;
        if ipv6_host.is_empty() {
            return None;
        }
        if !after_bracket.is_empty() {
            let port = after_bracket.strip_prefix(':')?;
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
        return Some(ipv6_host);
    }

    match authority.split_once(':') {
        Some((host, port)) => {
            if host.is_empty() || port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(host)
        }
        None => Some(authority),
    }
}

fn is_valid_mdns_local(lower_host: &str) -> bool {
    let Some(prefix) = lower_host.strip_suffix(".local") else {
        return false;
    };
    !prefix.is_empty()
        && prefix.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

fn is_loopback_authority(authority: &str) -> bool {
    let Some(host) = extract_authority_host(authority) else {
        return false;
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn prod_policy() -> OriginPolicy {
        OriginPolicy::new(false, Vec::new())
    }

    fn dev_policy() -> OriginPolicy {
        OriginPolicy::new(true, Vec::new())
    }

    #[test]
    fn permits_same_origin_local_lan_and_non_browser_requests() {
        let empty = HeaderMap::new();
        assert!(is_allowed_origin(&empty, &prod_policy()));

        for (host, origin) in [
            ("cantina.local:3000", "http://cantina.local:3000"),
            ("192.168.1.42:3000", "http://192.168.1.42:3000"),
            ("[::1]:3000", "http://[::1]:3000"),
            ("localhost:3000", "http://localhost:3000"),
        ] {
            let mut same = HeaderMap::new();
            same.insert(header::HOST, HeaderValue::from_str(host).unwrap());
            same.insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
            assert!(
                is_allowed_origin(&same, &prod_policy()),
                "failed for {host}"
            );
        }
    }

    #[test]
    fn rejects_dns_rebinding_host_unless_explicitly_allowed() {
        let mut rebound = HeaderMap::new();
        rebound.insert(header::HOST, HeaderValue::from_static("evil.example:3000"));
        rebound.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://evil.example:3000"),
        );

        assert!(!is_allowed_host(&rebound, &prod_policy()));
        assert!(!is_allowed_origin(&rebound, &prod_policy()));
        assert!(!is_allowed_origin(&rebound, &dev_policy()));

        let custom = OriginPolicy::new(false, vec!["evil.example".to_owned()]);
        assert!(is_allowed_host(&rebound, &custom));
        assert!(is_allowed_origin(&rebound, &custom));
    }

    #[test]
    fn allows_ipv4_and_ipv6_loopback_only_in_dev_mode() {
        for origin in [
            "http://localhost:5173",
            "http://127.0.0.1:5173",
            "http://[::1]:5173",
            "http://[::1]",
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:3000"));
            headers.insert(header::ORIGIN, HeaderValue::from_static(origin));

            assert!(
                is_allowed_origin(&headers, &dev_policy()),
                "expected dev mode to permit {origin}"
            );
            assert!(
                !is_allowed_origin(&headers, &prod_policy()),
                "expected prod mode to reject {origin}"
            );
        }
    }

    #[test]
    fn rejects_cross_site_and_foreign_origins() {
        let mut cross_site = HeaderMap::new();
        cross_site.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(!is_allowed_origin(&cross_site, &dev_policy()));

        let mut foreign = HeaderMap::new();
        foreign.insert(header::HOST, HeaderValue::from_static("127.0.0.1:3000"));
        foreign.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        assert!(!is_allowed_origin(&foreign, &dev_policy()));
    }
}
