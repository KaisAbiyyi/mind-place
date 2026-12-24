//! Phase 3B trusted-owner provisioning and credential-gated reads.
//! No network transport; never expose owner methods to external clients.
use crate::{
    mcp, BatchScope, Disclosure, IntegrationCore, IntegrationError, Result, ToolBatch,
    ToolBatchResponse,
};
use mind_place_security::SecurityGate;
use mind_place_state::{ClientCapability, ClientReadScope, ClientRecord, SourceScope, StateStore};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use zeroize::Zeroizing;

pub const CREDENTIAL_PREFIX: &str = "mpc_v1_";
pub const HOSTED_TUNNEL_CLIENT_NAME: &str = "Mind Place hosted tunnel (ephemeral read-only)";
/// MP-R1-WP08: reserved state-id prefix of a registered cloud-tier client
/// (see `oauth::registry`). The local tier refuses these ids, the cloud tier
/// requires them, and `ClientAuthority::issue` can never produce one.
pub const CLOUD_CLIENT_ID_PREFIX: &str = mind_place_state::WEB_CLIENT_ID_PREFIX;

pub fn is_cloud_client_id(id: &str) -> bool {
    id.starts_with(CLOUD_CLIENT_ID_PREFIX)
}

/// Reserved for the short-lived hosted tunnel credential so ordinary client
/// inventory management or startup orphan sweeps cannot collide with user clients.
pub fn is_reserved_hosted_tunnel_name(name: &str) -> bool {
    name.trim().eq_ignore_ascii_case(HOSTED_TUNNEL_CLIENT_NAME)
}

/// Amendment A §2, conditions L1, L3 and L4 of an "eligible local principal":
/// the request arrived on the local listener and the client is neither a cloud
/// registration nor the hosted tunnel. The tunnel helper dials the same loopback
/// listener, so L4 is what keeps hosted ChatGPT on its per-source grants. L2 (an
/// enabled client holding `read`) is checked live by the caller's authorization.
///
/// `tier_is_local` always comes from the listener the request arrived on, never
/// from the credential or anything the caller sends.
pub(crate) fn local_principal_eligible(tier_is_local: bool, client: &ClientRecord) -> bool {
    tier_is_local
        && !is_cloud_client_id(&client.id)
        && !is_reserved_hosted_tunnel_name(&client.display_name)
}

/// [`local_principal_eligible`] for an already authenticated client id. An
/// unknown client is not eligible.
pub(crate) fn is_eligible_local_principal(
    state: &StateStore,
    tier_is_local: bool,
    client_id: &str,
) -> Result<bool> {
    Ok(state
        .client(client_id)?
        .is_some_and(|client| local_principal_eligible(tier_is_local, &client)))
}

/// Which sources one credentialed request may read (Amendment A §3, MP-ADR-018
/// Amendment 2). Chosen here from the tier and the principal; the state layer
/// keeps returning lists and never means "all".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadScope {
    /// An eligible local principal: every source that is not redacted or
    /// forgotten, including ones saved later. Never materialized as a list.
    AllVisible { client_id: String },
    /// Everyone else: exactly the owner's per-source grants, default deny.
    Sources(BTreeSet<String>),
    /// A web app after the owner confirmed the sharing step: every source that
    /// is not redacted or forgotten, except the private ones. It is not a local
    /// principal and never opens staging or writing.
    AllExceptPrivate { private: BTreeSet<String> },
}

impl ReadScope {
    /// The hard source scope. Redaction is enforced separately in every case.
    pub fn source_scope(&self) -> SourceScope<'_> {
        match self {
            Self::AllVisible { .. } => SourceScope::All,
            Self::Sources(sources) => SourceScope::Only(sources),
            Self::AllExceptPrivate { private } => SourceScope::Except(private),
        }
    }

    /// Whether this one chat is in scope.
    pub fn permits(&self, source_id: &str) -> bool {
        self.source_scope().permits(source_id)
    }

    /// Whether the owner granted this chat to this client one by one. Only such
    /// a client already knew the chat existed, so only it may be told that the
    /// chat was forgotten; under a default-open scope a forgotten chat must
    /// behave like an unknown one.
    fn granted_one_by_one(&self, source_id: &str) -> bool {
        match self {
            Self::Sources(sources) => sources.contains(source_id),
            Self::AllVisible { .. } | Self::AllExceptPrivate { .. } => false,
        }
    }

    /// The scope of a request that is not an eligible local principal's.
    fn for_others(local_listener: bool, scope: ClientReadScope) -> Self {
        let mut granted: BTreeSet<String> = scope.sources.into_iter().collect();
        match scope.web {
            // The listener decides, not a product name: only a web app on the
            // gateway listener, after confirmation, reads by default.
            Some(web) if web.confirmed && !local_listener => Self::AllExceptPrivate {
                private: web.private,
            },
            // A web app that has not confirmed keeps its per-chat list, less
            // the private chats: those are hidden from every web app.
            Some(web) => {
                granted.retain(|source| !web.private.contains(source));
                Self::Sources(granted)
            }
            None => Self::Sources(granted),
        }
    }
}

/// Secret is intentionally not Debug/Serialize/Clone.
pub struct IssuedClient {
    pub client: ClientRecord,
    credential: Zeroizing<String>,
}
impl IssuedClient {
    pub fn credential(&self) -> &str {
        self.credential.as_str()
    }
}

fn new_credential() -> Result<Zeroizing<String>> {
    new_credential_from(|bytes| getrandom::fill(bytes).map_err(|_| ()))
}
/// The generator is a parameter only so a test can prove that a credential is
/// exactly its output and that a failing generator issues nothing.
fn new_credential_from(
    fill: impl FnOnce(&mut [u8]) -> std::result::Result<(), ()>,
) -> Result<Zeroizing<String>> {
    let mut bytes = [0u8; 32];
    fill(&mut bytes).map_err(|_| IntegrationError::CredentialGeneration)?;
    let credential = format!(
        "{CREDENTIAL_PREFIX}{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    bytes.fill(0);
    Ok(Zeroizing::new(credential))
}
/// Stored form of an access key.
///
/// Plain SHA-256 is the right function here, and a password hash would not be:
/// the key is 256 bits from the operating system's random generator
/// ([`new_credential`]), so there is nothing to guess offline. No password, PIN
/// or other owner-chosen text can get here: any other shape is refused before
/// hashing. The owner password is handled only by `mind-place-security`
/// (Argon2id).
pub(crate) fn credential_hash(token: &str) -> Result<String> {
    if token.len() != CREDENTIAL_PREFIX.len() + 64
        || !token.starts_with(CREDENTIAL_PREFIX)
        || !token[CREDENTIAL_PREFIX.len()..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(IntegrationError::AccessDenied);
    }
    Ok(format!("{:x}", Sha256::digest(token.as_bytes())))
}

/// Local owner-only methods; future MCP/HTTP handlers must authenticate
/// separately and must NEVER dispatch these based on a read credential.
pub struct ClientAuthority<'a> {
    state: &'a StateStore,
    security: &'a SecurityGate,
}
impl<'a> ClientAuthority<'a> {
    pub fn new(state: &'a StateStore, security: &'a SecurityGate) -> Self {
        Self { state, security }
    }
    pub fn issue(&self, name: &str, capabilities: &[ClientCapability]) -> Result<IssuedClient> {
        if is_reserved_hosted_tunnel_name(name) {
            return Err(mind_place_state::StateError::InvalidValue.into());
        }
        self.issue_internal(name, capabilities)
    }

    /// Issues an ephemeral read-only credential exclusively for the hosted tunnel.
    pub fn issue_ephemeral_hosted_tunnel(&self) -> Result<IssuedClient> {
        self.issue_internal(HOSTED_TUNNEL_CLIENT_NAME, &[ClientCapability::Read])
    }

    fn issue_internal(
        &self,
        name: &str,
        capabilities: &[ClientCapability],
    ) -> Result<IssuedClient> {
        let lease = self.security.require_unlocked()?;
        let credential = new_credential()?;
        let hash = credential_hash(&credential)?;
        let id = format!("client:v1:{}", &hash[..48]);
        let client = self.state.issue_client(&id, name, &hash, capabilities)?;
        self.security.validate_lease(lease)?;
        Ok(IssuedClient { client, credential })
    }
    pub fn rotate(&self, id: &str) -> Result<IssuedClient> {
        // A cloud registration never holds an `mpc_v1_` credential: rotating
        // one in would hand a cloud client a local-tier bearer.
        if is_cloud_client_id(id) {
            return Err(mind_place_state::StateError::InvalidValue.into());
        }
        let lease = self.security.require_unlocked()?;
        let credential = new_credential()?;
        let hash = credential_hash(&credential)?;
        self.state.rotate_client_hash(id, &hash)?;
        let client = self
            .state
            .client(id)?
            .ok_or(IntegrationError::AccessDenied)?;
        self.security.validate_lease(lease)?;
        Ok(IssuedClient { client, credential })
    }
    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        let lease = self.security.require_unlocked()?;
        self.state.set_client_enabled(id, enabled)?;
        self.security.validate_lease(lease)?;
        Ok(())
    }
    pub fn revoke(&self, id: &str) -> Result<()> {
        let lease = self.security.require_unlocked()?;
        self.state.revoke_client(id)?;
        self.security.validate_lease(lease)?;
        Ok(())
    }
    pub fn set_capability(
        &self,
        id: &str,
        capability: ClientCapability,
        grant: bool,
    ) -> Result<()> {
        let lease = self.security.require_unlocked()?;
        self.state.set_client_capability(id, capability, grant)?;
        self.security.validate_lease(lease)?;
        Ok(())
    }
    /// MP-7MCP-02: grant a client read access to individual archive sources
    /// (default deny, no wildcard). Owner-only, requires a live unlock lease.
    pub fn grant_read_sources(&self, id: &str, sources: &[String]) -> Result<usize> {
        let lease = self.security.require_unlocked()?;
        let changed = self.state.grant_client_read_sources(id, sources)?;
        self.security.validate_lease(lease)?;
        Ok(changed)
    }
    pub fn revoke_read_sources(&self, id: &str, sources: &[String]) -> Result<usize> {
        let lease = self.security.require_unlocked()?;
        let changed = self.state.revoke_client_read_sources(id, sources)?;
        self.security.validate_lease(lease)?;
        Ok(changed)
    }
    pub fn revoke_all_read_sources(&self, id: &str) -> Result<usize> {
        let lease = self.security.require_unlocked()?;
        let changed = self.state.revoke_all_client_read_sources(id)?;
        self.security.validate_lease(lease)?;
        Ok(changed)
    }
    pub fn read_sources(&self, id: &str) -> Result<Vec<String>> {
        let lease = self.security.require_unlocked()?;
        let sources = self.state.client_read_sources(id)?;
        self.security.validate_lease(lease)?;
        Ok(sources)
    }
    /// MP-ADR-018 Amendment 2, owner-only. The one private list shared by
    /// every web app.
    pub fn private_sources(&self) -> Result<BTreeSet<String>> {
        let lease = self.security.require_unlocked()?;
        let sources = self.state.private_sources()?;
        self.security.validate_lease(lease)?;
        Ok(sources)
    }
    /// How many private chats still exist (forgotten ones are not counted).
    pub fn private_source_count(&self) -> Result<usize> {
        let lease = self.security.require_unlocked()?;
        let count = self.state.visible_private_source_count()?;
        self.security.validate_lease(lease)?;
        Ok(count)
    }
    pub fn set_private_sources(&self, add: &[String], remove: &[String]) -> Result<usize> {
        let lease = self.security.require_unlocked()?;
        let changed = self.state.set_private_sources(add, remove)?;
        self.security.validate_lease(lease)?;
        Ok(changed)
    }
    /// The owner finished the sharing step for one web app.
    pub fn confirm_web_sharing(&self, id: &str, add: &[String], remove: &[String]) -> Result<()> {
        let lease = self.security.require_unlocked()?;
        self.state.confirm_web_sharing(id, add, remove)?;
        self.security.validate_lease(lease)?;
        Ok(())
    }
    pub fn web_sharing_confirmed(&self, id: &str) -> Result<bool> {
        let lease = self.security.require_unlocked()?;
        let confirmed = self.state.web_sharing_confirmed(id)?;
        self.security.validate_lease(lease)?;
        Ok(confirmed)
    }
    /// Retired by Amendment A (decision Y): curated staging needs no per-topic
    /// grant, so this fails closed with no side effect. Existing
    /// `curate_topic:` rows are inert; they can still be listed and revoked.
    pub fn grant_curation_topic(&self, _id: &str, _topic_id: &str) -> Result<bool> {
        self.security.require_unlocked()?;
        Err(mind_place_state::StateError::InvalidValue.into())
    }
    pub fn revoke_curation_topic(&self, id: &str, topic_id: &str) -> Result<bool> {
        let lease = self.security.require_unlocked()?;
        let changed = self.state.revoke_client_curation_topic(id, topic_id)?;
        self.security.validate_lease(lease)?;
        Ok(changed)
    }
    pub fn curation_topics(&self, id: &str) -> Result<Vec<String>> {
        let lease = self.security.require_unlocked()?;
        let topics = self.state.client_curation_topics(id)?;
        self.security.validate_lease(lease)?;
        Ok(topics)
    }
    pub fn authorize(&self, token: &str, capability: ClientCapability) -> Result<String> {
        self.authorize_hash(&credential_hash(token)?, capability)
    }

    /// As `authorize`, for a caller that already holds the stored credential
    /// hash (the cloud tier resolves it from a gateway access token; it never
    /// holds an `mpc_v1_` bearer).
    pub(crate) fn authorize_hash(
        &self,
        hash: &str,
        capability: ClientCapability,
    ) -> Result<String> {
        let lease = self.security.require_unlocked()?;
        let client = self
            .state
            .authorize_client_hash(hash, capability)?
            .ok_or(IntegrationError::AccessDenied)?;
        self.security.validate_lease(lease)?;
        Ok(client)
    }
}

/// Visit every source reference in a request or result tree. Fails closed on a
/// malformed reference. Shared by the redaction and the read-scope guards.
fn for_each_source_ref(value: &Value, mut visit: impl FnMut(&str) -> Result<()>) -> Result<()> {
    let mut pending = vec![value];
    let mut visited = 0usize;
    while let Some(node) = pending.pop() {
        visited += 1;
        if visited > 20_000 {
            return Err(IntegrationError::ResourceLimit);
        }
        match node {
            Value::Object(map) => {
                for (name, value) in map {
                    if matches!(name.as_str(), "source_id" | "source_ref") {
                        visit(value.as_str().ok_or(IntegrationError::AccessDenied)?)?;
                    } else if name == "source_ids" {
                        let ids = value.as_array().ok_or(IntegrationError::AccessDenied)?;
                        for source in ids {
                            visit(source.as_str().ok_or(IntegrationError::AccessDenied)?)?;
                        }
                    } else {
                        pending.push(value);
                    }
                }
            }
            Value::Array(values) => pending.extend(values),
            _ => {}
        }
    }
    Ok(())
}

/* Strict post-result privacy guard for the credentialed MCP dispatcher.
A stale FTS generation may still contain pre-redaction snippets; never
serialize those snippets to a model even if source indexing has not caught
up. Fail closed on malformed source references. */
fn reject_redacted_sources(state: &StateStore, value: &Value) -> Result<()> {
    for_each_source_ref(value, |source| {
        if state.source_is_redacted(source)? {
            return Err(IntegrationError::AccessDenied);
        }
        Ok(())
    })
}

/// MP-7MCP-02 defense in depth: no result may name a source outside the
/// client's scope, even if an upstream filter were bypassed.
fn reject_out_of_scope_results(read: &ReadScope, value: &Value) -> Result<()> {
    for_each_source_ref(value, |source| {
        if !read.permits(source) {
            return Err(IntegrationError::AccessDenied);
        }
        Ok(())
    })
}

impl IntegrationCore<'_> {
    /// Read requests use the SAME unlock lease as Phase 3A, and current
    /// authoritative client capability is checked at every callback.
    /// No credentials, queries or source contents enter the audit.
    ///
    /// `tier` is the listener the request arrived on. Only on [`mcp::Tier::Local`]
    /// can the credential be an eligible local principal that reads every
    /// visible source (Amendment A decision Z).
    pub fn execute_client_batch(
        &self,
        state: &StateStore,
        tier: mcp::Tier<'_>,
        credential: &str,
        batch: &ToolBatch,
    ) -> Result<ToolBatchResponse> {
        self.execute_client_batch_observed(state, tier, credential, batch, &mut || {})
    }

    /// Test seam (not for production callers): `observe` runs at the start of
    /// every live-authority recheck, so a test can mutate grants or the client
    /// mid-request and prove the batch fails closed.
    #[doc(hidden)]
    pub fn execute_client_batch_observed(
        &self,
        state: &StateStore,
        tier: mcp::Tier<'_>,
        credential: &str,
        batch: &ToolBatch,
        observe: &mut dyn FnMut(),
    ) -> Result<ToolBatchResponse> {
        // The fence and lease are taken before the credential is even parsed,
        // exactly as before the hash-based split.
        let _privacy = self.disclosure_fence()?;
        self.security.require_unlocked()?;
        let hash = credential_hash(credential)?;
        let local_listener = matches!(tier, mcp::Tier::Local);
        self.execute_client_batch_hash_observed(
            state,
            &hash,
            batch,
            Disclosure::Local,
            local_listener,
            observe,
        )
    }

    /// MP-R1-WP08: the same credential-gated read, keyed by the stored
    /// credential hash. The cloud tier reaches it from a gateway access
    /// token, so it never handles an `mpc_v1_` bearer. Every authority rule
    /// (read grants, live recheck, policy revision, redaction, audit) is the
    /// one above; only the way the hash is obtained differs.
    pub(crate) fn execute_client_batch_hash(
        &self,
        state: &StateStore,
        hash: &str,
        batch: &ToolBatch,
    ) -> Result<ToolBatchResponse> {
        self.execute_client_batch_hash_observed(
            state,
            hash,
            batch,
            Disclosure::Remote,
            false,
            &mut || {},
        )
    }

    fn execute_client_batch_hash_observed(
        &self,
        state: &StateStore,
        hash: &str,
        batch: &ToolBatch,
        disclosure: Disclosure,
        local_listener: bool,
        observe: &mut dyn FnMut(),
    ) -> Result<ToolBatchResponse> {
        let observe = std::cell::RefCell::new(observe);
        // MP-9C: one shared privacy disclosure fence spans the argument
        // pre-check, every tool call, the post-result authority check and the
        // returned response. A redaction commit (exclusive) therefore either
        // completes before this batch's first visibility decision or waits
        // until its response exists. Acquired before any state connection
        // (re-entrant when the caller already holds it).
        let _privacy = self.disclosure_fence()?;
        self.security.require_unlocked()?;
        let hash = hash.to_owned();
        // One consistent snapshot of the credential, its policy revision, its
        // read grants and, for a web app, its sharing step and the private
        // list. A credential with no grants and no confirmed sharing step reads
        // nothing (default deny) but is otherwise a normal, authenticated
        // client.
        let scope = match state.authorize_client_read_scope(&hash)? {
            Some(scope) => scope,
            None => {
                state.audit_client_read(None, "read_denied")?;
                return Err(IntegrationError::AccessDenied);
            }
        };
        let client = scope.client_id.clone();
        let revision = scope.policy_revision;
        // Decision Z: an eligible local principal reads every visible source and
        // its grant rows are inert. Client id and display name are immutable,
        // so this cannot change during the request.
        let read = if is_eligible_local_principal(state, local_listener, &client)? {
            ReadScope::AllVisible {
                client_id: client.clone(),
            }
        } else {
            ReadScope::for_others(local_listener, scope)
        };
        state.audit_client_read(Some(&client), "read_attempt")?;
        // Check direct source filters before accessing any raw/index bytes.
        // Only ids the client was GRANTED one by one are tested for redaction:
        // any other id must behave exactly like an unknown one (empty result or
        // InvalidQuery), so a forgotten source it never had access to is not
        // distinguishable from a source that was merely never granted. Under a
        // read-all or all-except-private scope nothing is tested here: a
        // forgotten or private source must behave like an unknown one.
        for call in &batch.calls {
            for_each_source_ref(&call.arguments, |source| {
                if read.granted_one_by_one(source) && state.source_is_redacted(source)? {
                    return Err(IntegrationError::AccessDenied);
                }
                Ok(())
            })?;
        }
        // Every authorization callback re-reads live authority: the credential
        // must still resolve to this client AND the client's policy revision
        // must be unchanged, so a grant, revoke, disable, rotation or capability
        // change during the request fails the whole batch closed.
        let authorize = || {
            (observe.borrow_mut())();
            if state
                .authorize_client_hash(&hash, ClientCapability::Read)?
                .as_deref()
                == Some(client.as_str())
                && state.client_policy_revision(&client)? == Some(revision)
            {
                Ok(())
            } else {
                Err(IntegrationError::AccessDenied)
            }
        };
        // Stale index hits for redacted sources are dropped (not rejected) so
        // the response is indistinguishable from "no match".
        // MP-9C: hidden sources are excluded from ranking by failing closed
        // on a stale projection; prune it and retry once so the client sees
        // only visible results and no stale-generation signal.
        let run = || {
            self.execute_batch_disclosing(
                disclosure,
                Some(state),
                batch,
                authorize,
                &mut mind_place_index::AuthorityVisibility(state),
                BatchScope::Client(&read),
            )
        };
        let result = match run() {
            Err(IntegrationError::Index(mind_place_index::IndexError::StaleGeneration)) => self
                .prune_stale_projection(state, authorize)
                .and_then(|()| run()),
            other => other,
        };
        // Defense in depth: recheck every returned source against fresh
        // authority and the read grants. Anything still naming a redacted or
        // ungranted source fails closed.
        let result = result.and_then(|response| {
            for item in &response.results {
                reject_redacted_sources(state, &item.result)?;
                reject_out_of_scope_results(&read, &item.result)?;
            }
            authorize()?;
            Ok(response)
        });
        state.audit_client_read(
            Some(&client),
            if result.is_ok() {
                "read_completed"
            } else {
                "read_failed"
            },
        )?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_confirmed_web_app_on_the_gateway_reads_by_default() {
        use mind_place_state::WebSharing;
        let ids = |list: &[&str]| {
            list.iter()
                .map(|s| (*s).to_owned())
                .collect::<BTreeSet<_>>()
        };
        let scope = |web: Option<WebSharing>| ClientReadScope {
            client_id: "client".into(),
            policy_revision: 1,
            sources: vec!["a".into(), "b".into()],
            web,
        };
        let web = |confirmed| {
            Some(WebSharing {
                confirmed,
                private: ids(&["b"]),
            })
        };
        let open = ReadScope::for_others(false, scope(web(true)));
        assert_eq!(
            open,
            ReadScope::AllExceptPrivate {
                private: ids(&["b"])
            }
        );
        assert!(open.permits("a") && open.permits("never-listed") && !open.permits("b"));
        for (listener, state) in [(false, web(false)), (true, web(true)), (true, web(false))] {
            assert_eq!(
                ReadScope::for_others(listener, scope(state)),
                ReadScope::Sources(ids(&["a"]))
            );
        }
        // Not a web registration (the hosted tunnel, a local key): exactly its
        // grants, and no grant means nothing.
        for listener in [false, true] {
            assert_eq!(
                ReadScope::for_others(listener, scope(None)),
                ReadScope::Sources(ids(&["a", "b"]))
            );
        }
        assert!(!ReadScope::Sources(BTreeSet::new()).permits("a"));
    }

    #[test]
    fn hashed_credentials_are_exactly_the_random_generators_output() {
        let credential = new_credential_from(|bytes| {
            assert_eq!(bytes.len(), 32);
            bytes.iter_mut().enumerate().for_each(|(i, b)| *b = i as u8);
            Ok(())
        })
        .unwrap();
        let digits: String = (0u8..32).map(|b| format!("{b:02x}")).collect();
        assert_eq!(*credential, format!("{CREDENTIAL_PREFIX}{digits}"));
        assert!(new_credential_from(|_| Err(())).is_err());

        let issued: std::collections::HashSet<String> = (0..64)
            .map(|_| credential_hash(&new_credential().unwrap()).unwrap())
            .collect();
        assert_eq!(issued.len(), 64);

        for chosen in [
            "correct horse battery staple".to_owned(),
            "12345678".to_owned(),
            CREDENTIAL_PREFIX.to_owned(),
            format!("{CREDENTIAL_PREFIX}hunter2"),
            format!("{CREDENTIAL_PREFIX}{}", "A".repeat(64)),
            "a".repeat(64),
        ] {
            assert!(credential_hash(&chosen).is_err(), "{chosen}");
        }
    }
}
