//! MP-ADR-018 D2, T5: pre-registered cloud clients.
//!
//! A registration is an ordinary state client record (the existing `clients`
//! table: enabled/disabled/revoked, read grants, policy revision, audit), so
//! no schema migration is needed and every local authority rule applies.
//! Three things set it apart:
//!
//! * its state id has the reserved prefix `client:v1:cloud:<class><mode>:`,
//!   which the local tier refuses and the cloud tier requires;
//! * its stored credential hash is domain-separated from `mpc_v1_` hashes
//!   (confidential: client id + secret; public: client id only), so no local
//!   bearer can ever match it;
//! * the class and the token-endpoint auth mode are encoded in the client id
//!   *and* bound by the id hash, so they are fixed at registration.
//!
//! The client id and secret are shown once; only hashes are stored.
use super::{ClientClass, ClientMode};
use crate::{IntegrationError, Result};
use mind_place_security::SecurityGate;
use mind_place_state::{ClientCapability, StateStore};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const CLIENT_ID_PREFIX: &str = "mpg_v1_";
pub const CLIENT_SECRET_PREFIX: &str = "mpg_cs_v1_";
/// Reserved state-id prefix of every cloud registration.
pub const CLOUD_STATE_ID_PREFIX: &str = crate::clients::CLOUD_CLIENT_ID_PREFIX;
const CLIENT_ID_HEX: usize = 32;
const SECRET_HEX: usize = 64;

fn class_code(class: ClientClass) -> char {
    match class {
        ClientClass::Claude => 'c',
        ClientClass::GeminiApp => 'g',
    }
}
fn mode_code(mode: ClientMode) -> char {
    match mode {
        ClientMode::Confidential => 's',
        ClientMode::Public => 'p',
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn random_hex(len_bytes: usize) -> Result<Zeroizing<String>> {
    let mut bytes = Zeroizing::new(vec![0u8; len_bytes]);
    getrandom::fill(&mut bytes).map_err(|_| IntegrationError::CredentialGeneration)?;
    Ok(Zeroizing::new(hex(&bytes)))
}

fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A parsed, well-formed client id. Says nothing about whether it is
/// registered or enabled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedClientId {
    pub class: ClientClass,
    pub mode: ClientMode,
    pub state_id: String,
}

pub fn parse_client_id(client_id: &str) -> Option<ParsedClientId> {
    let rest = client_id.strip_prefix(CLIENT_ID_PREFIX)?;
    let bytes = rest.as_bytes();
    if bytes.len() != 3 + CLIENT_ID_HEX || bytes[2] != b'_' {
        return None;
    }
    let class = match bytes[0] {
        b'c' => ClientClass::Claude,
        b'g' => ClientClass::GeminiApp,
        _ => return None,
    };
    let mode = match bytes[1] {
        b's' => ClientMode::Confidential,
        b'p' => ClientMode::Public,
        _ => return None,
    };
    if !is_lower_hex(&rest[3..], CLIENT_ID_HEX) {
        return None;
    }
    Some(ParsedClientId {
        class,
        mode,
        state_id: state_id_for(client_id, class, mode),
    })
}

/// A well-formed client id whose registration exists and is enabled. A read
/// error, a missing row and a revoked row all count as "not registered".
pub fn registered_client(state: &StateStore, client_id: &str) -> Option<ParsedClientId> {
    let parsed = parse_client_id(client_id)?;
    state
        .client(&parsed.state_id)
        .ok()
        .flatten()
        .filter(|record| record.state == "enabled")
        .map(|_| parsed)
}

fn state_id_for(client_id: &str, class: ClientClass, mode: ClientMode) -> String {
    let mut hash = Sha256::new();
    hash.update(b"mind-place/oauth/client-id/v1\0");
    hash.update(client_id.as_bytes());
    let digest = hex(&hash.finalize());
    format!(
        "{CLOUD_STATE_ID_PREFIX}{}{}:{}",
        class_code(class),
        mode_code(mode),
        &digest[..40]
    )
}

/// Class and mode of a cloud registration, from its state id alone.
pub fn parse_state_id(state_id: &str) -> Option<(ClientClass, ClientMode)> {
    let rest = state_id.strip_prefix(CLOUD_STATE_ID_PREFIX)?;
    let bytes = rest.as_bytes();
    if bytes.len() != 3 + 40 || bytes[2] != b':' || !is_lower_hex(&rest[3..], 40) {
        return None;
    }
    let class = match bytes[0] {
        b'c' => ClientClass::Claude,
        b'g' => ClientClass::GeminiApp,
        _ => return None,
    };
    let mode = match bytes[1] {
        b's' => ClientMode::Confidential,
        b'p' => ClientMode::Public,
        _ => return None,
    };
    Some((class, mode))
}

/// Stored credential hash of a confidential client. Domain-separated, so it
/// can never equal the SHA-256 of an `mpc_v1_` bearer.
pub(crate) fn confidential_hash(client_id: &str, secret: &str) -> Option<String> {
    let body = secret.strip_prefix(CLIENT_SECRET_PREFIX)?;
    if !is_lower_hex(body, SECRET_HEX) {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(b"mind-place/oauth/client-secret/v1\0");
    hash.update(client_id.as_bytes());
    hash.update(b"\0");
    hash.update(secret.as_bytes());
    Some(hex(&hash.finalize()))
}

/// Stored credential hash of a public-mode client (no secret exists).
pub(crate) fn public_hash(client_id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"mind-place/oauth/public-client/v1\0");
    hash.update(client_id.as_bytes());
    hex(&hash.finalize())
}

/// Owner-visible registration. No credential material.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct CloudClientRecord {
    pub id: String,
    pub display_name: String,
    pub class: ClientClass,
    pub mode: ClientMode,
    pub state: String,
}

/// The one-time result of a registration. Not Debug/Clone/Serialize.
pub struct RegisteredClient {
    pub record: CloudClientRecord,
    client_id: Zeroizing<String>,
    client_secret: Option<Zeroizing<String>>,
}
impl RegisteredClient {
    pub fn client_id(&self) -> &str {
        &self.client_id
    }
    /// `None` for a public-mode client.
    pub fn client_secret(&self) -> Option<&str> {
        self.client_secret.as_deref().map(String::as_str)
    }
}

pub(crate) fn register(
    state: &StateStore,
    security: &SecurityGate,
    display_name: &str,
    class: ClientClass,
    mode: ClientMode,
) -> Result<RegisteredClient> {
    let lease = security.require_unlocked()?;
    if crate::clients::is_reserved_hosted_tunnel_name(display_name) {
        return Err(mind_place_state::StateError::InvalidValue.into());
    }
    let suffix = random_hex(CLIENT_ID_HEX / 2)?;
    let client_id = Zeroizing::new(format!(
        "{CLIENT_ID_PREFIX}{}{}_{}",
        class_code(class),
        mode_code(mode),
        suffix.as_str()
    ));
    let parsed = parse_client_id(&client_id).ok_or(IntegrationError::CredentialGeneration)?;
    let (client_secret, hash) = match mode {
        ClientMode::Confidential => {
            let secret = Zeroizing::new(format!(
                "{CLIENT_SECRET_PREFIX}{}",
                random_hex(SECRET_HEX / 2)?.as_str()
            ));
            let hash = confidential_hash(&client_id, &secret)
                .ok_or(IntegrationError::CredentialGeneration)?;
            (Some(secret), hash)
        }
        ClientMode::Public => (None, public_hash(&client_id)),
    };
    let record = state.issue_client(
        &parsed.state_id,
        display_name,
        &hash,
        &[ClientCapability::Read],
    )?;
    security.validate_lease(lease)?;
    Ok(RegisteredClient {
        record: CloudClientRecord {
            id: record.id,
            display_name: record.display_name,
            class,
            mode,
            state: record.state,
        },
        client_id,
        client_secret,
    })
}

pub(crate) fn list(state: &StateStore) -> Result<Vec<CloudClientRecord>> {
    let mut out = Vec::new();
    let mut after: Option<String> = None;
    // Bounded walk of the credentialed inventory (pages of 50).
    for _ in 0..200 {
        let page = state.list_credentialed_clients(after.as_deref(), 50)?;
        let done = page.len() < 50;
        after = page.last().map(|c| c.id.clone());
        for client in page {
            if let Some((class, mode)) = parse_state_id(&client.id) {
                out.push(CloudClientRecord {
                    id: client.id,
                    display_name: client.display_name,
                    class,
                    mode,
                    state: client.state,
                });
            }
        }
        if done {
            return Ok(out);
        }
    }
    Err(IntegrationError::ResourceLimit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_id_binds_class_and_mode() {
        let id = format!("{CLIENT_ID_PREFIX}cs_{}", "a".repeat(32));
        let parsed = parse_client_id(&id).unwrap();
        assert_eq!(parsed.class, ClientClass::Claude);
        assert_eq!(parsed.mode, ClientMode::Confidential);
        assert_eq!(
            parse_state_id(&parsed.state_id),
            Some((ClientClass::Claude, ClientMode::Confidential))
        );
        // Flipping the mode letter yields a different state id.
        let flipped = format!("{CLIENT_ID_PREFIX}cp_{}", "a".repeat(32));
        assert_ne!(parse_client_id(&flipped).unwrap().state_id, parsed.state_id);
        for bad in [
            "",
            "mpg_v1_xs_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "mpg_v1_cx_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "mpg_v1_cs_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "mpg_v1_cs_aaaa",
            "mpc_v1_cs_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            assert!(parse_client_id(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn stored_hashes_are_domain_separated() {
        let id = format!("{CLIENT_ID_PREFIX}gs_{}", "b".repeat(32));
        let secret = format!("{CLIENT_SECRET_PREFIX}{}", "c".repeat(64));
        let conf = confidential_hash(&id, &secret).unwrap();
        assert_ne!(conf, public_hash(&id));
        assert_ne!(conf, format!("{:x}", Sha256::digest(secret.as_bytes())));
        assert!(confidential_hash(&id, "mpc_v1_aaaa").is_none());
    }
}
