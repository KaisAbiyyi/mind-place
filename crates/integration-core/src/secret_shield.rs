//! MP-R1-WP09: Secret-Shield-style masking for the cloud tier.
//!
//! Curated text (titles, summaries, bodies and the short evidence quotes the
//! curator stored) and the raw conversation text the owner granted for search
//! and fetch can contain something a person pasted into a chat: an API key, a
//! bearer token, a password, a private key, a link to a machine on the owner's
//! network. Before a cloud-tier reply leaves the server every string value in
//! the payload passes through [`mask_value`], which replaces obvious secrets
//! with a fixed marker. It is a best-effort filter for *obvious* shapes, not a
//! data-loss-prevention guarantee; the cloud catalog and the owner's per-client
//! read grants remain the real boundary.
//!
//! Raw reads are also masked before they are cut: `memory_fetch` runs
//! [`mask_text`] over each whole message ahead of the client's budget and
//! cursor, and `memory_search` cuts its snippet from the masked whole
//! message, never from the index's own (unmasked) snippet.
//!
//! Masking never lengthens a string without bound (each match becomes a short
//! marker) and never touches object keys, numbers or booleans, so the reply
//! schema is unchanged.
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

pub const MASK_SECRET: &str = "[masked secret]";
pub const MASK_PRIVATE_KEY: &str = "[masked private key]";
pub const MASK_PRIVATE_URL: &str = "[masked private link]";

/// Every exact marker a rule can leave in text (`[masked]` is the one the
/// rules that keep a prefix write).
pub(crate) const MARKERS: [&str; 4] = ["[masked]", MASK_SECRET, MASK_PRIVATE_KEY, MASK_PRIVATE_URL];

struct Rule {
    pattern: Regex,
    replacement: &'static str,
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let rule = |pattern: &str, replacement: &'static str| Rule {
            pattern: Regex::new(pattern).expect("static secret-shield pattern"),
            replacement,
        };
        vec![
            // PEM private keys (any algorithm), including truncated blocks.
            rule(
                r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----(?s:.*?)(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)",
                MASK_PRIVATE_KEY,
            ),
            // Credentials embedded in a URL: scheme://user:pass@host
            rule(
                r"(?i)\b([a-z][a-z0-9+.\-]{1,20}://)[^\s/:@]{1,256}:[^\s/@]{1,256}@",
                "${1}[masked]@",
            ),
            // Links to the owner's own network or machine.
            rule(
                r"(?i)\b(?:https?|wss?|ftp)://(?:localhost|127\.\d{1,3}\.\d{1,3}\.\d{1,3}|0\.0\.0\.0|10\.\d{1,3}\.\d{1,3}\.\d{1,3}|192\.168\.\d{1,3}\.\d{1,3}|172\.(?:1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3}|169\.254\.\d{1,3}\.\d{1,3}|\[(?:::1|f[cd][0-9a-f:]*|fe80:[0-9a-f:]*)\]|[a-z0-9\-]{1,63}(?:\.[a-z0-9\-]{1,63})*\.(?:local|localhost|internal|intranet|lan|home|corp|home\.arpa|ts\.net))(?::\d{1,5})?(?:[/?#][^\s<>\x22'`)\]]*)?",
                MASK_PRIVATE_URL,
            ),
            // Well-known token shapes (vendor prefixes).
            rule(
                concat!(
                    r"\b(?:",
                    r"sk-ant-[A-Za-z0-9_\-]{16,}",
                    r"|sk-(?:proj-|svcacct-|admin-)?[A-Za-z0-9_\-]{20,}",
                    r"|gh[pousr]_[A-Za-z0-9]{30,}",
                    r"|github_pat_[A-Za-z0-9_]{30,}",
                    r"|glpat-[A-Za-z0-9_\-]{20,}",
                    r"|xox[abprs]-[A-Za-z0-9\-]{10,}",
                    r"|(?:AKIA|ASIA)[0-9A-Z]{16}",
                    r"|AIza[0-9A-Za-z_\-]{35}",
                    r"|ya29\.[0-9A-Za-z_\-]{20,}",
                    r"|hf_[A-Za-z0-9]{30,}",
                    r"|npm_[A-Za-z0-9]{36}",
                    r"|(?:sk|rk|pk)_live_[A-Za-z0-9]{20,}",
                    r"|SG\.[A-Za-z0-9_\-]{16,}\.[A-Za-z0-9_\-]{16,}",
                    r"|mpc_v1_[A-Za-z0-9_\-]{16,}",
                    // Mind Place's own gateway OAuth secrets: access, refresh,
                    // authorization code, consent ticket and client secret.
                    r"|mpg_(?:at|rt|ac|cn|cs)_v1_[A-Za-z0-9_\-]{16,}",
                    r")"
                ),
                MASK_SECRET,
            ),
            // JSON Web Tokens.
            rule(
                r"\beyJ[A-Za-z0-9_\-]{8,}\.eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}",
                MASK_SECRET,
            ),
            // Authorization header values.
            rule(
                r"(?i)\b(bearer|basic|token)\s+[A-Za-z0-9._~+/=\-]{16,}",
                "${1} [masked]",
            ),
            // Secret query parameters in any URL that survived the rules above.
            rule(
                r"(?i)([?&](?:access_token|refresh_token|id_token|token|api[_-]?key|apikey|key|sig|signature|client_secret|password|passwd|secret|auth)=)[^&#\s\x22'<>]{4,}",
                "${1}[masked]",
            ),
            // key = value / key: value assignments of obvious secret names.
            rule(
                r#"(?i)\b((?:api[_-]?key|access[_-]?key|secret[_-]?key|access[_-]?token|refresh[_-]?token|auth[_-]?token|client[_-]?secret|private[_-]?key|password|passwd|pwd|passphrase|secret|token)["']?\s*[:=]\s*)["']?[^\s"',;&]{6,}["']?"#,
                "${1}[masked]",
            ),
        ]
    })
}

/// Masks obvious secrets in one string. Returns the masked text and the
/// number of replacements made.
pub fn mask_text(input: &str) -> (String, usize) {
    let mut text = input.to_owned();
    let mut count = 0usize;
    for rule in rules() {
        let hits = rule.pattern.find_iter(&text).count();
        if hits == 0 {
            continue;
        }
        count += hits;
        text = rule
            .pattern
            .replace_all(&text, rule.replacement)
            .into_owned();
    }
    (text, count)
}

/// Masks every string value in `value` in place (object keys are left as
/// they are). Returns the total number of replacements.
pub fn mask_value(value: &mut Value) -> usize {
    match value {
        Value::String(text) => {
            let (masked, count) = mask_text(text);
            if count > 0 {
                *text = masked;
            }
            count
        }
        Value::Array(items) => items.iter_mut().map(mask_value).sum(),
        Value::Object(map) => map.values_mut().map(mask_value).sum(),
        Value::Null | Value::Bool(_) | Value::Number(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn masked(input: &str) -> String {
        mask_text(input).0
    }

    #[test]
    fn masks_vendor_tokens() {
        // Synthetic shapes only, split so no literal looks like a live token.
        for (prefix, rest) in [
            ("sk-ant-", "api03-AbCdEfGhIjKlMnOpQrStUvWxYz012345"),
            ("sk-proj-", "AbCdEfGhIjKlMnOpQrStUvWxYz0123"),
            ("ghp", "_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789"),
            ("github", "_pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuvwxyz"),
            ("glpat", "-AbCdEfGhIjKlMnOpQrSt"),
            ("xoxb", "-123456789012-abcdefghij"),
            ("AKIA", "IOSFODNN7EXAMPLE"),
            ("AIza", "SyA-1234567890abcdefghijklmnopqrstu"),
            ("hf", "_AbCdEfGhIjKlMnOpQrStUvWxYz012345"),
            ("sk_live", "_AbCdEfGhIjKlMnOpQrSt"),
            ("mpc_v1", "_AbCdEfGhIjKlMnOpQrSt"),
            ("mpg_at", "_v1_AbCdEfGhIjKlMnOpQrSt"),
            ("mpg_rt", "_v1_AbCdEfGhIjKlMnOpQrSt-_0123"),
            ("mpg_ac", "_v1_AbCdEfGhIjKlMnOpQrSt"),
            ("mpg_cn", "_v1_AbCdEfGhIjKlMnOpQrSt"),
            ("mpg_cs", "_v1_0123456789abcdef0123456789abcdef"),
            ("eyJ", "hbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U"),
        ] {
            let secret = format!("{prefix}{rest}");
            let secret = secret.as_str();
            let out = masked(&format!("my key is {secret} ok"));
            assert!(!out.contains(secret), "shape {prefix} not masked");
            assert!(out.contains(MASK_SECRET), "shape {prefix} has no marker");
            assert!(
                out.starts_with("my key is ") && out.ends_with(" ok"),
                "shape {prefix} changed surrounding text"
            );
        }
    }

    #[test]
    fn masks_assignments_headers_and_query_secrets() {
        let cases = [
            ("password = hunter2hunter2", "hunter2hunter2"),
            ("API_KEY: \"abcd1234efgh5678\"", "abcd1234efgh5678"),
            ("client_secret=zzzzzzzzzzzz", "zzzzzzzzzzzz"),
            (
                "Authorization: Bearer abcdefghijklmnop.qrstuvwx",
                "abcdefghijklmnop.qrstuvwx",
            ),
            (
                "https://api.example.com/v1?token=abcdef123456&x=1",
                "abcdef123456",
            ),
            ("https://bob:s3cretpass@example.com/repo.git", "s3cretpass"),
        ];
        for (index, (input, secret)) in cases.into_iter().enumerate() {
            let out = masked(input);
            assert!(!out.contains(secret), "case {index} not masked");
        }
        assert_eq!(
            masked("https://api.example.com/v1?token=abcdef123456&x=1"),
            "https://api.example.com/v1?token=[masked]&x=1"
        );
    }

    #[test]
    fn masks_private_keys_and_private_links() {
        let pem = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----";
        assert_eq!(
            masked(&format!("key:\n{pem}\nend")),
            format!("key:\n{MASK_PRIVATE_KEY}\nend")
        );
        for link in [
            "http://localhost:8080/admin",
            "https://127.0.0.1:43731/mcp",
            "http://192.168.1.20/router",
            "http://10.0.0.5:9000/",
            "https://172.20.3.4/x",
            "https://nas.local/share",
            "https://mind-place.tailnet-123.ts.net/mcp",
            "http://[::1]:3000/",
            "https://wiki.corp/page?id=1",
        ] {
            let out = masked(&format!("see {link} please"));
            assert!(!out.contains(link), "{link} -> {out}");
            assert_eq!(out, format!("see {MASK_PRIVATE_URL} please"), "{link}");
        }
    }

    #[test]
    fn leaves_ordinary_text_and_public_links_alone() {
        for text in [
            "Decided to use SQLCipher for the vault.",
            "Read https://www.rust-lang.org/learn and https://github.com/owner/repo",
            "The token budget is 4000 tokens per shard.",
            "a password manager is recommended",
            "sha256:2b4bbce50a079516f00ba7",
            "Version 172.16 of the doc",
            "my secret: plan",
        ] {
            let (out, count) = mask_text(text);
            assert_eq!(count, 0, "{text} -> {out}");
            assert_eq!(out, text);
        }
    }

    #[test]
    fn masks_every_string_value_but_not_keys_or_numbers() {
        let mut value = json!({
            "password": "not-a-secret-key-name-only",
            "nodes": [{
                "title": "Server notes",
                "body": "login with password=correcthorsebattery at http://10.1.2.3/",
                "confidence": 0.9,
                "evidence": [{"excerpt": "export OPENAI_API_KEY=sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz0123"}]
            }]
        });
        let count = mask_value(&mut value);
        assert!(count >= 3, "{count}");
        let text = value.to_string();
        assert!(!text.contains("correcthorsebattery"));
        assert!(!text.contains("10.1.2.3"));
        assert!(!text.contains("sk-proj-AbCd"));
        assert!(value.get("password").is_some(), "keys untouched");
        assert_eq!(value["nodes"][0]["confidence"], json!(0.9));
        assert_eq!(value["nodes"][0]["title"], json!("Server notes"));
    }
}
