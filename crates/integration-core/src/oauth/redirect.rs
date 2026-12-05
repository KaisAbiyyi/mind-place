//! MP-ADR-018 D3: redirect URI allow-list per client class, exact match.
//!
//! A wildcard exists only as a path prefix on the three Google hosts. Every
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
/// Path prefixes allowed on each Google host. `*` = one or more characters.
pub const GOOGLE_REDIRECT_PREFIXES: [&str; 2] = ["/r/", "/a/"];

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
                && GOOGLE_REDIRECT_PREFIXES.iter().any(|prefix| {
                    path.strip_prefix(prefix)
                        .is_some_and(|tail| !tail.is_empty())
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
    fn gemini_prefix_rules() {
        for host in GOOGLE_REDIRECT_HOSTS {
            for prefix in GOOGLE_REDIRECT_PREFIXES {
                let ok = format!("https://{host}{prefix}app-id-example-com");
                assert!(redirect_allowed(ClientClass::GeminiApp, &ok), "{ok}");
            }
        }
        for bad in [
            "https://oauth-redirect.googleusercontent.com/r/",
            "https://oauth-redirect.googleusercontent.com/r",
            "https://oauth-redirect.googleusercontent.com/rx/app",
            "https://oauth-redirect.googleusercontent.com/b/app",
            "https://evil.oauth-redirect.googleusercontent.com/r/app",
            "https://oauth-redirect.googleusercontent.com.evil.test/r/app",
            "https://oauth-redirect.googleusercontent.com:8443/r/app",
            "http://oauth-redirect.googleusercontent.com/r/app",
            "https://oauth-redirect.googleusercontent.com/r/app?x=1",
            "https://oauth-redirect.googleusercontent.com/r/app#x",
            "https://u:p@oauth-redirect.googleusercontent.com/r/app",
            "https://oauth-redirect.googleusercontent.com/r/../a/app",
            "https://oauth-redirect.googleusercontent.com/r/a%2fb",
            "https://oauth-redirect.googleusercontent.com/r/a%2Fb",
            "https://oauth-redirect.googleusercontent.com/r/%2e%2e/x",
            "https://oauth-redirect.googleusercontent.com/r/a\\b",
            "https://oauth-redirect.googleusercontent.com/r//x",
            "https://OAUTH-REDIRECT.googleusercontent.com/r/app",
            "https://vertexaisearch.cloud.google.com/oauth-redirect",
            CLAUDE_REDIRECT,
        ] {
            assert!(!redirect_allowed(ClientClass::GeminiApp, bad), "{bad}");
        }
    }
}
