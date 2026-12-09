//! MP-ADR-018 D3: redirect URI allow-list per client class, exact match.
//!
//! A wildcard exists only as one path prefix on the three Google hosts:
//! `/r/user_bound_custom-mcp-<id>` (owner decision after Gate L, risk (d):
//! the Gemini app's custom-MCP callback; `/r/*` and `/a/*` are no longer
//! accepted). `<id>` is 1..=128 of `[A-Za-z0-9_-]`. Every
//! candidate first passes a strict shape check: `https`, no userinfo, no
//! port, no query, no fragment, no `..`, no backslash, no percent-encoded
//! slash/backslash/dot, no whitespace or control characters. Matching is
//! byte-exact (no case folding, no normalization).
use super::ClientClass;

/// The only Claude callback (claude.ai web, Desktop, mobile, Cowork).
pub const CLAUDE_REDIRECT: &str = "https://claude.ai/api/mcp/auth_callback";

/// Google hosts on which a path-prefix wildcard is allowed.
pub const GOOGLE_REDIRECT_HOSTS: [&str; 3] = [
    "oauth-redirect.googleusercontent.com",
    "oauth-redirect-sandbox.googleusercontent.com",
    "oauth-redirect-test.googleusercontent.com",
];
/// The only path prefix allowed on each Google host; the remainder is the
/// Gemini app's per-user custom-MCP id.
pub const GOOGLE_REDIRECT_PREFIX: &str = "/r/user_bound_custom-mcp-";
/// Upper bound on the id after [`GOOGLE_REDIRECT_PREFIX`].
pub const MAX_GOOGLE_REDIRECT_ID_LEN: usize = 128;

/// Upper bound on a redirect URI; longer values are rejected unparsed.
pub const MAX_REDIRECT_URI_LEN: usize = 512;

/// Splits `https://host/path` into `(host, path)` after the shape checks.
fn split_https(uri: &str) -> Option<(&str, &str)> {
    if uri.is_empty() || uri.len() > MAX_REDIRECT_URI_LEN || !uri.is_ascii() {
        return None;
    }
    if uri
        .bytes()
        .any(|b| b.is_ascii_control() || b == b' ' || b == b'\\')
    {
        return None;
    }
    // No query, fragment or userinfo anywhere.
    if uri.contains(['?', '#', '@']) {
        return None;
    }
    if uri.contains("..") {
        return None;
    }
    let lower = uri.to_ascii_lowercase();
    // Percent-encoded '/', '\' and '.' could smuggle segments or traversal.
    if lower.contains("%2f") || lower.contains("%5c") || lower.contains("%2e") {
        return None;
    }
    let rest = uri.strip_prefix("https://")?;
    let slash = rest.find('/')?;
    let (host, path) = rest.split_at(slash);
    // Exact host: no port (a port is a different origin form), no empty host.
    if host.is_empty() || host.contains(':') {
        return None;
    }
    if path.contains("//") {
        return None;
    }
    Some((host, path))
}

/// True only when `uri` is on the allow-list of `class`.
pub fn redirect_allowed(class: ClientClass, uri: &str) -> bool {
    let Some((host, path)) = split_https(uri) else {
        return false;
    };
    match class {
        ClientClass::Claude => uri == CLAUDE_REDIRECT,
        ClientClass::GeminiApp => {
            GOOGLE_REDIRECT_HOSTS.contains(&host)
                && path.strip_prefix(GOOGLE_REDIRECT_PREFIX).is_some_and(|id| {
                    (1..=MAX_GOOGLE_REDIRECT_ID_LEN).contains(&id.len())
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_exact_only() {
        assert!(redirect_allowed(ClientClass::Claude, CLAUDE_REDIRECT));
        for bad in [
            "https://claude.ai/api/mcp/auth_callback/",
            "https://claude.ai/api/mcp/auth_callbackx",
            "https://Claude.ai/api/mcp/auth_callback",
            "https://claude.ai:443/api/mcp/auth_callback",
            "http://claude.ai/api/mcp/auth_callback",
            "https://claude.com/api/mcp/auth_callback",
            "https://claude.ai/api/mcp/auth_callback?x=1",
            "https://claude.ai/api/mcp/auth_callback#f",
            "https://user@claude.ai/api/mcp/auth_callback",
            "https://oauth-redirect.googleusercontent.com/r/app",
        ] {
            assert!(!redirect_allowed(ClientClass::Claude, bad), "{bad}");
        }
    }

    #[test]
    fn gemini_user_bound_custom_mcp_only() {
        for host in GOOGLE_REDIRECT_HOSTS {
            for id in [
                "a",
                "1234567890",
                "AbC_def-42",
                &"x".repeat(MAX_GOOGLE_REDIRECT_ID_LEN),
            ] {
                let ok = format!("https://{host}{GOOGLE_REDIRECT_PREFIX}{id}");
                assert!(redirect_allowed(ClientClass::GeminiApp, &ok), "{ok}");
            }
        }
        let too_long = format!(
            "https://oauth-redirect.googleusercontent.com{GOOGLE_REDIRECT_PREFIX}{}",
            "x".repeat(MAX_GOOGLE_REDIRECT_ID_LEN + 1)
        );
        for bad in [
            // The earlier, broader prefixes are no longer accepted.
            "https://oauth-redirect.googleusercontent.com/r/app",
            "https://oauth-redirect.googleusercontent.com/r/app-id-example-com",
            "https://oauth-redirect.googleusercontent.com/a/app",
            "https://oauth-redirect.googleusercontent.com/a/user_bound_custom-mcp-1",
            "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-",
            "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp",
            "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcpX1",
            "https://oauth-redirect.googleusercontent.com/r/USER_BOUND_CUSTOM-MCP-1",
            "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-1/extra",
            "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-1.2",
            "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-1%20",
            "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-a~b",
            &too_long,
            "https://oauth-redirect.googleusercontent.com/r/",
            "https://oauth-redirect.googleusercontent.com/r",
            "https://oauth-redirect.googleusercontent.com/rx/app",
            "https://oauth-redirect.googleusercontent.com/b/app",
            "https://evil.oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-1",
            "https://oauth-redirect.googleusercontent.com.evil.test/r/user_bound_custom-mcp-1",
            "https://oauth-redirect.googleusercontent.com:8443/r/user_bound_custom-mcp-1",
            "http://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-1",
            "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-1?x=1",
            "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-1#x",
            "https://u:p@oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-1",
            "https://oauth-redirect.googleusercontent.com/r/../r/user_bound_custom-mcp-1",
            "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-a%2fb",
            "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-a\\b",
            "https://oauth-redirect.googleusercontent.com/r//user_bound_custom-mcp-1",
            "https://OAUTH-REDIRECT.googleusercontent.com/r/user_bound_custom-mcp-1",
            "https://vertexaisearch.cloud.google.com/oauth-redirect",
            CLAUDE_REDIRECT,
        ] {
            assert!(!redirect_allowed(ClientClass::GeminiApp, bad), "{bad}");
        }
    }
}
