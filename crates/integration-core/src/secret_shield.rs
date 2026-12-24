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
use regex::{Captures, Regex};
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
    replace: Replace,
}

#[derive(Clone, Copy)]
enum Replace {
    /// Every match is replaced with this template.
    Match(&'static str),
    /// Group 1 is the name and is kept; the other group that matched is the
    /// value. The value is replaced only when [`needs_mask`] says so.
    Value { min_chars: usize },
    /// Like `Value`, for wording that ordinary sentences also use ("the
    /// password is …"): only a value that [`looks_secret`] is replaced.
    Spoken,
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let compile = |pattern: &str, replace: Replace| Rule {
            pattern: Regex::new(pattern).expect("static secret-shield pattern"),
            replace,
        };
        let rule = |pattern: &str, template: &'static str| compile(pattern, Replace::Match(template));
        // A marker left by an earlier rule counts as one piece of a value, so
        // the space inside it does not end the value half way.
        let marker = MARKERS.map(regex::escape).join("|");
        vec![
            // PEM private keys (any algorithm), including truncated blocks.
            rule(
                r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----(?s:.*?)(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)",
                MASK_PRIVATE_KEY,
            ),
            // Links to the owner's own network or machine, in any scheme and
            // with any credentials in front of the host. Runs before the
            // credentials rule, which would otherwise leave the host behind.
            rule(
                r"(?i)\b[a-z][a-z0-9+.\-]{1,20}://(?:[^\s/]*@)?(?:localhost|127\.\d{1,3}\.\d{1,3}\.\d{1,3}|0\.0\.0\.0|10\.\d{1,3}\.\d{1,3}\.\d{1,3}|192\.168\.\d{1,3}\.\d{1,3}|172\.(?:1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3}|169\.254\.\d{1,3}\.\d{1,3}|\[(?:::1|f[cd][0-9a-f:]*|fe80:[0-9a-f:]*)\]|[a-z0-9\-]{1,63}(?:\.[a-z0-9\-]{1,63})*\.(?:local|localhost|internal|intranet|lan|home|corp|home\.arpa|ts\.net))(?::\d{1,5})?(?:[/?#][^\s<>\x22'`)\]]*)?",
                MASK_PRIVATE_URL,
            ),
            // Credentials embedded in a URL: scheme://user:pass@host (the
            // user may be empty).
            rule(
                r"(?i)\b([a-z][a-z0-9+.\-]{1,20}://)[^\s/:@]{0,256}:[^\s/@]{1,256}@",
                "${1}[masked]@",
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
                    r"|GOCSPX-[A-Za-z0-9_\-]{20,}",
                    r"|whsec_[A-Za-z0-9+/=]{24,}",
                    r"|sbp_[A-Za-z0-9]{30,}",
                    // Telegram and Discord bot tokens.
                    r"|\d{8,10}:[A-Za-z0-9_\-]{35}",
                    r"|[MNO][A-Za-z0-9_\-]{23,28}\.[A-Za-z0-9_\-]{6}\.[A-Za-z0-9_\-]{27,}",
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
            compile(
                &format!(
                    r"(?i)([?&](?:access_token|refresh_token|id_token|token|api[_-]?key|apikey|key|sig|signature|client_secret|password|passwd|secret|auth)=)((?:{marker}|[^&#\s\x22'<>])+)"
                ),
                Replace::Value { min_chars: 4 },
            ),
            // key = value / key: value assignments of obvious secret names,
            // also behind a prefix joined with `_` or `-` (`DB_PASSWORD`). A
            // quoted value is taken whole; its closing quote may not run into
            // a word, so an unclosed quote cannot pair with a later one.
            compile(
                &format!(
                    r#"(?i)\b((?:[a-z0-9]*[_\-])*(?:api[_-]?key|access[_-]?key|secret[_-]?key|access[_-]?token|refresh[_-]?token|auth[_-]?token|client[_-]?secret|private[_-]?key|password(?:nya|ku|mu)?|kata[ _-]?sandi(?:nya|ku|mu)?|passwd|pwd|passphrase|secret|token)["']?\s*[:=]\s*)(?:"((?:\\.|[^"\\\r\n])+)"\B|'((?:\\.|[^'\\\r\n])+)'\B|["']?((?:{marker}|[^\s"',;&])+)["']?)"#
                ),
                Replace::Value { min_chars: 6 },
            ),
            // The same in a sentence, in English and Indonesian: "the wifi
            // password is …", "kata sandi wifi adalah …", "sandinya …",
            // "sandi: …". The words also occur in ordinary text, so the value
            // has to look like a password.
            compile(
                &format!(
                    r#"(?i)\b((?:(?:password|passwd|passphrase|passcode|kata[ ]sandi|sandi)(?:nya|ku|mu)?(?:[ ]+[a-z0-9\-]{{1,20}}){{0,2}}[ ]+(?:is|adalah|yaitu|ialah)|(?:kata[ ]sandi|sandi|password)(?:nya|ku|mu)|sandi(?:nya|ku|mu)?(?:[ ]+[a-z0-9\-]{{1,20}}){{0,2}}[ ]*[:=])[: ]*)(?:"([^"\r\n]+)"|'([^'\r\n]+)'|((?:{marker}|[^\s"',;])+))"#
                ),
                Replace::Spoken,
            ),
        ]
    })
}

/// Whether a named value still holds something to hide. A value made only of
/// markers and punctuation was masked by an earlier rule or pass: replacing it
/// again would mangle the marker and count one secret twice. Letters or digits
/// beside a marker get the whole value masked, so text that merely starts like
/// a marker hides nothing.
fn needs_mask(value: &str, min_chars: usize) -> bool {
    let mut rest = value.to_owned();
    for marker in MARKERS {
        rest = rest.replace(marker, "");
    }
    if rest.len() == value.len() {
        value.chars().count() >= min_chars
    } else {
        rest.chars().any(char::is_alphanumeric)
    }
}

/// Whether a word after "the password is" can be a password rather than the
/// rest of a sentence: at least six characters with a digit or one of
/// `!@#$%^&*+=` inside, or a quoted phrase of several words. "required",
/// "12 characters" and "case-sensitive" are none of these.
fn looks_secret(value: &str) -> bool {
    let value = value.trim_end_matches(['.', '!', '?', ')', ':']);
    let words = value.split_whitespace().count();
    needs_mask(value, 6)
        && (words >= 3
            || value
                .chars()
                .any(|c| c.is_ascii_digit() || "!@#$%^&*+=".contains(c)))
}

/// Masks obvious secrets in one string. Returns the masked text and the
/// number of replacements that changed it.
pub fn mask_text(input: &str) -> (String, usize) {
    let mut text = input.to_owned();
    let mut count = 0usize;
    for rule in rules() {
        let mut hits = 0usize;
        let replaced = rule
            .pattern
            .replace_all(&text, |found: &Captures<'_>| match rule.replace {
                Replace::Match(template) => {
                    hits += 1;
                    let mut out = String::new();
                    found.expand(template, &mut out);
                    out
                }
                Replace::Value { .. } | Replace::Spoken => {
                    let value = found.iter().skip(2).flatten().next();
                    let hide = |value: &str| match rule.replace {
                        Replace::Value { min_chars } => needs_mask(value, min_chars),
                        _ => looks_secret(value),
                    };
                    if value.is_some_and(|value| hide(value.as_str())) {
                        hits += 1;
                        format!("{}[masked]", &found[1])
                    } else {
                        found[0].to_owned()
                    }
                }
            });
        if hits > 0 {
            count += hits;
            text = replaced.into_owned();
        }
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
            ("GOCSPX", "-AbCdEfGhIjKlMnOpQrStUvWxYz01"),
            ("whsec", "_AbCdEfGhIjKlMnOpQrStUvWxYz012345"),
            ("sbp", "_0123456789abcdef0123456789abcdef01234567"),
            ("123456789", ":AAbCdEfGhIjKlMnOpQrStUvWxYz01234567"),
            ("MTIzNDU2Nzg5MDEyMzQ1Njc4", ".AbCdEf.AbCdEfGhIjKlMnOpQrStUvWxYz012345678"),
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

    // The assertions below name a case by its index only, so a failure never
    // prints a synthetic secret.

    #[test]
    fn masks_env_style_names_with_a_prefix() {
        let value = concat!("wJalrXUtnFEMI/K7MDENG/", "bPxRfiCYEXAMPLEKEY");
        for (index, name) in [
            "DB_PASSWORD",
            "POSTGRES_PASSWORD",
            "AWS_SECRET_ACCESS_KEY",
            "GOOGLE_CLIENT_SECRET",
            "MYSQL_ROOT_PWD",
            "x-auth-token",
            "App__Db__Password",
        ]
        .into_iter()
        .enumerate()
        {
            let (out, count) = mask_text(&format!("export {name}={value} # ok"));
            assert!(
                out == format!("export {name}=[masked] # ok"),
                "case {index}"
            );
            assert_eq!(count, 1, "case {index}");
        }
    }

    #[test]
    fn masks_private_links_that_carry_credentials_whole() {
        for (index, link) in [
            "http://admin:s3cretpass@192.168.1.20/router/config",
            "postgres://app:s3cretpass@db.corp.internal:5432/main",
            "redis://:s3cretpass@10.0.0.7:6379/0",
            "mongodb://app:s3cr@tpass@localhost/main",
            "ssh://root@nas.local/volume1",
            "jdbc:postgresql://172.16.0.9/main",
        ]
        .into_iter()
        .enumerate()
        {
            let (out, count) = mask_text(&format!("see {link} please"));
            let kept = if link.starts_with("jdbc:") {
                "jdbc:"
            } else {
                ""
            };
            assert!(
                out == format!("see {kept}{MASK_PRIVATE_URL} please"),
                "case {index}"
            );
            assert_eq!(count, 1, "case {index}");
        }
    }

    #[test]
    fn masks_a_url_password_with_an_empty_user() {
        let out = masked("redis://:s3cretpassword@cache.example.com:6379/0");
        assert!(out == "redis://[masked]@cache.example.com:6379/0");
    }

    #[test]
    fn masks_a_quoted_value_whole() {
        for (index, (input, expected)) in [
            (
                r#"password="correct horse battery staple" ok"#,
                "password=[masked] ok",
            ),
            (
                "PASSWORD: 'correct horse, battery; staple & more'",
                "PASSWORD: [masked]",
            ),
            (
                r#"{"client_secret": "ab \"cd\" ef, gh", "x": 1}"#,
                r#"{"client_secret": [masked], "x": 1}"#,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(masked(input) == expected, "case {index}");
        }
        // A quote that was never closed must not pair with a later one and
        // swallow the next assignment's name.
        let out = masked(r#"password=" then token="abcdefgh12345""#);
        assert!(!out.contains("abcdefgh12345"));
    }

    #[test]
    fn a_marker_is_never_masked_or_counted_again() {
        let key = format!("{}{}", "sk-proj-", "AbCdEfGhIjKlMnOpQrStUvWxYz0123");
        for (index, (input, expected)) in [
            (format!("api_key={key}"), format!("api_key={MASK_SECRET}")),
            (
                format!("API_KEY=\"{key}\""),
                format!("API_KEY=\"{MASK_SECRET}\""),
            ),
            (format!("token={key}."), format!("token={MASK_SECRET}.")),
            (
                format!("/cb?token={key}&x=1"),
                format!("/cb?token={MASK_SECRET}&x=1"),
            ),
            (
                "password=http://localhost/x".to_owned(),
                format!("password={MASK_PRIVATE_URL}"),
            ),
            (
                "password=hunter2hunter2".to_owned(),
                "password=[masked]".to_owned(),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let (out, count) = mask_text(&input);
            assert!(out == expected, "case {index}");
            assert_eq!(count, 1, "case {index}");
            let mut again = Value::String(out);
            assert_eq!(mask_value(&mut again), 0, "case {index}");
            assert!(again == Value::String(expected), "case {index}");
        }
        // Text that only starts like a marker hides nothing.
        for (index, input) in [
            "password=[masked]hunter2hunter2",
            r#"password="[masked secret] hunter2hunter2""#,
            "/cb?token=[masked]hunter2hunter2",
        ]
        .into_iter()
        .enumerate()
        {
            assert!(!masked(input).contains("hunter2"), "case {index}");
        }
    }

    #[test]
    fn masks_passwords_in_english_and_indonesian_sentences() {
        for (index, (input, expected)) in [
            (
                "The wifi password is hunter2hunter2 ok",
                "The wifi password is [masked] ok",
            ),
            (
                r#"the password for staging is "correct horse battery staple""#,
                "the password for staging is [masked]",
            ),
            ("Kata sandi: kucinghitam99 ya", "Kata sandi: [masked] ya"),
            ("kata_sandi=rahasiabanget", "kata_sandi=[masked]"),
            (
                "kata sandi wifi adalah Kopi#Susu lho",
                "kata sandi wifi adalah [masked] lho",
            ),
            ("sandinya kopi12345 ya", "sandinya [masked] ya"),
            ("passwordnya: kopi12345", "passwordnya: [masked]"),
            ("sandi wifi: kopi12345", "sandi wifi: [masked]"),
        ]
        .into_iter()
        .enumerate()
        {
            let (out, count) = mask_text(input);
            assert!(out == expected, "case {index}");
            assert_eq!(count, 1, "case {index}");
            assert_eq!(mask_text(&out).1, 0, "case {index}");
        }
    }

    #[test]
    fn leaves_ordinary_text_and_public_links_alone() {
        for text in [
            "The password is required for every sign-in.",
            "A password is at least 12 characters long.",
            "The password is case-sensitive.",
            "Your password is wrong, try again",
            "Sandi Morse dan sandi Caesar dibahas di bab 3.",
            "Sandi: sejarah kriptografi",
            "Kata sandi harus minimal 12 karakter.",
            "Kata sandinya harus diganti setiap 90 hari.",
            "Sandi adalah cara menyembunyikan pesan.",
            "Pak Sandi datang jam 10:30 pagi",
            "Meeting 12345678:30 menit",
            "mode=whsec_ and prefix sbp_ only",
            "max_tokens=128000",
            "token_budget: 400000",
            "primary_key=customer_id",
            "SORT_KEY=created_at",
            "has_password=false",
            "password_policy: strict-mode",
            "postgres://db.example.com/app",
            "git clone ssh://git@github.com/owner/repo.git",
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
