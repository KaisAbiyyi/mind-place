//! Trusted owner-only MP-9C one-time physical-forget intent protocol.
//!
//! An authorized, explicit preview can commit *logical* source redaction and
//! an immutable pending-erasure receipt. Until MP-9E independently reconciles
//! monotonic authority and retained backups, no physical-erasure completion
//! can be asserted or issued by this module. No MCP/renderer exposure.
use crate::{
    source_record, source_redaction, verify_source_record, Result, StateError, StateStore,
};
use mind_place_security::{vault_fence::VaultWriterFence, OwnerReauthentication};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

const INTENT_PREFIX: &str = "privacy:forget-preview:v1:";
const PROGRESS_PREFIX: &str = "privacy:forget-progress:v1:";
const EXPIRY_MS: i64 = 10 * 60 * 1000;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct SourceForgetPreview {
    pub source_id: String,
    /// Show only through a trusted, unlocked owner session; never log or export.
    pub one_time_token: String,
    pub preview_sha256: String,
    pub affected_claims: usize,
    pub shared_claims: usize,
    pub expires_at_ms: i64,
    /// False: archive/object enumeration and backup disposition are mandatory.
    pub physical_inventory_complete: bool,
    pub retained_backup_review_required: bool,
    /// Import evidence that names this source, counted by the encrypted
    /// archive inside this step's privacy lock and bound into
    /// `preview_sha256` (MP-R1-WP01 phase 2 §7). `None` without a hook.
    pub import_impact: Option<ImportForgetImpact>,
    /// Curated records (CNF v1) this forget would conceal. Always counted from
    /// the same transaction and bound into `preview_sha256` (MP-R1-WP03-F1).
    pub curated_impact: CuratedForgetImpact,
}

/// Curated records concealed once a source is forgotten, counted with exactly
/// the rules the read surfaces use to hide them, so the preview cannot promise
/// less than the tombstone does. Counts are distinct records, historical
/// revisions included, because a concealed node hides its whole history.
///
/// A logical tombstone keeps immutable curated quotes until physical erase;
/// that is the same disclosed limit as `physical_inventory_complete: false`.
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
pub struct CuratedForgetImpact {
    /// Accepted nodes with any revision whose evidence cites the source.
    pub nodes: u64,
    /// Accepted edges whose own evidence cites the source, or either of whose
    /// endpoint nodes is concealed through it.
    pub edges: u64,
    /// Topic memberships of the source itself, citing it as evidence, or
    /// holding a concealed curated node or memory claim.
    pub topic_memberships: u64,
}

/// Vault import records that name a source (counted by index-core).
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
pub struct ImportForgetImpact {
    /// Distinct import evidence records.
    pub evidence: u64,
    /// Import disposition rows (all importer versions and jobs).
    pub dispositions: u64,
}

/// Counts import records for a source id. It runs INSIDE the forget step's
/// own exclusive privacy lock and state transaction, so an import cannot
/// change the count between this call and the commit. It must not take the
/// privacy fence itself.
pub type ImportImpactHook<'a> = &'a dyn Fn(&str) -> Result<ImportForgetImpact>;

/// Binds the import count into the preview hash. Without a hook the hash is
/// exactly the earlier one.
fn bind_import_impact(impact_sha256: String, import: Option<ImportForgetImpact>) -> String {
    match import {
        None => impact_sha256,
        Some(import) => sha(format!(
            "mp-r1-import-impact/v1\0{impact_sha256}\0{}\0{}",
            import.evidence, import.dispositions
        )
        .as_bytes()),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SourceForgetProgress {
    pub source_id: String,
    pub owner_client_id: String,
    pub confirmed_at_ms: i64,
    pub stage: String,
    /// This value is intentionally never true in the current implementation.
    pub physical_erase_verified: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    version: u32,
    source_id: String,
    owner_client_id: String,
    token_sha256: String,
    impact_sha256: String,
    reason_sha256: String,
    expires_at_ms: i64,
    unlock_epoch: u64,
}

fn unlock_epoch(store: &StateStore) -> u64 {
    store.cipher_key.as_ref().map_or(0, |key| key.lease_epoch())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha(input: &[u8]) -> String {
    format!("{:x}", Sha256::digest(input))
}

fn source_id_valid(id: &str) -> bool {
    id.len() == 71
        && id.starts_with("src:v1:")
        && id[7..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn now_ms() -> Result<i64> {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| StateError::Corrupt)?
        .as_millis();
    i64::try_from(ms).map_err(|_| StateError::Corrupt)
}

fn owner(db: &Connection, token_sha256: &str) -> Result<String> {
    if token_sha256.len() != 64
        || !token_sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(StateError::MemoryDenied);
    }
    db.query_row(
        "SELECT c.id FROM clients c
         JOIN client_credentials k ON k.client_id=c.id
         JOIN client_capabilities p ON p.client_id=c.id
         WHERE k.token_sha256=?1 AND c.state='enabled'
           AND p.capability='admin' AND p.revoked_at IS NULL",
        [token_sha256],
        |row| row.get(0),
    )
    .optional()?
    .ok_or(StateError::MemoryDenied)
}

fn source_exists(db: &Connection, id: &str) -> Result<()> {
    if !source_id_valid(id) {
        return Err(StateError::InvalidValue);
    }
    let src = db
        .query_row(
            "SELECT id,provider,source_namespace,source_kind,key_type,source_key
         FROM source_identities WHERE id=?1",
            [id],
            source_record,
        )
        .optional()?
        .ok_or(StateError::InvalidValue)?;
    verify_source_record(&src)?;
    Ok(())
}

/// Claims that cite `?1` as support, event evidence or a relation endpoint.
const CLAIMS_CITING_SOURCE: &str = "SELECT claim_id FROM claim_evidence WHERE source_ref=?1
         UNION SELECT claim_id FROM memory_claim_event_evidence WHERE source_ref=?1
         UNION SELECT from_claim_id FROM memory_claim_relations WHERE source_ref=?1
         UNION SELECT to_claim_id FROM memory_claim_relations WHERE source_ref=?1
         UNION SELECT from_claim_id FROM memory_claim_relation_resolutions WHERE source_ref=?1
         UNION SELECT to_claim_id FROM memory_claim_relation_resolutions WHERE source_ref=?1";

/// Nodes with any revision whose evidence cites `?1` (the concealment rule of
/// `curated_node_has_redacted_source`, which inspects every revision).
const NODES_CITING_SOURCE: &str =
    "SELECT node_id FROM curated_node_evidence_spans WHERE source_ref=?1";

/// Everything one forget step discloses and binds into the preview hash.
struct FullImpact {
    claims: usize,
    shared_claims: usize,
    import: Option<ImportForgetImpact>,
    curated: CuratedForgetImpact,
    sha256: String,
}

/// Single computation used by BOTH preview and confirm, inside the step's own
/// transaction, so the two cannot drift: claims, then the optional import
/// hook, then curated records, bound in that fixed order.
fn full_impact(
    db: &Connection,
    id: &str,
    actor_id: &str,
    import_hook: Option<ImportImpactHook<'_>>,
) -> Result<FullImpact> {
    let (claims, shared_claims, sha256) = impact(db, id, actor_id)?;
    let import = import_hook.map(|hook| hook(id)).transpose()?;
    let sha256 = bind_import_impact(sha256, import);
    let (curated, sha256) = bind_curated_impact(db, id, sha256)?;
    Ok(FullImpact {
        claims,
        shared_claims,
        import,
        curated,
        sha256,
    })
}

fn ids_for(db: &Connection, sql: &str, id: &str) -> Result<Vec<String>> {
    let mut stmt = db.prepare(sql)?;
    let rows = stmt
        .query_map([id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Counts curated records the tombstone would conceal and binds their sorted
/// identifiers into the preview hash. Identifiers (not only counts) are bound
/// so a different set of equal size also invalidates the preview.
fn bind_curated_impact(
    db: &Connection,
    id: &str,
    impact_sha256: String,
) -> Result<(CuratedForgetImpact, String)> {
    let nodes = ids_for(
        db,
        &format!("SELECT DISTINCT node_id FROM ({NODES_CITING_SOURCE}) ORDER BY node_id"),
        id,
    )?;
    let edges = ids_for(
        db,
        &format!(
            "SELECT id FROM curated_edges
             WHERE id IN (SELECT edge_id FROM curated_edge_evidence_spans WHERE source_ref=?1)
                OR from_node_id IN ({NODES_CITING_SOURCE})
                OR to_node_id IN ({NODES_CITING_SOURCE})
             ORDER BY id"
        ),
        id,
    )?;
    let memberships = ids_for(
        db,
        &format!(
            "SELECT tm.id FROM topic_memberships tm
             JOIN topics t ON t.id = tm.topic_id
             WHERE t.lifecycle='active'
               AND tm.status IN ('active','superseded','retracted')
               AND (
                    (tm.member_kind='source' AND tm.member_id=?1)
                 OR tm.evidence_source_ref=?1
                 OR (tm.member_kind='curated_node' AND tm.member_id IN ({NODES_CITING_SOURCE}))
                 OR (tm.member_kind='memory_claim' AND tm.member_id IN ({CLAIMS_CITING_SOURCE}))
               )
             ORDER BY tm.id"
        ),
        id,
    )?;
    let mut bytes = format!(
        "mp-r1-curated-impact/v1\0{impact_sha256}\0{}\0{}\0{}",
        nodes.len(),
        edges.len(),
        memberships.len()
    )
    .into_bytes();
    for group in [&nodes, &edges, &memberships] {
        for record in group {
            bytes.push(0);
            bytes.extend_from_slice(record.as_bytes());
        }
        bytes.push(1);
    }
    let count = |group: &[String]| u64::try_from(group.len()).map_err(|_| StateError::Corrupt);
    Ok((
        CuratedForgetImpact {
            nodes: count(&nodes)?,
            edges: count(&edges)?,
            topic_memberships: count(&memberships)?,
        },
        sha(&bytes),
    ))
}

/// Includes relation endpoints and historical event evidence, not just the
/// present claim state. Any evidence clock change invalidates the preview.
fn impact(db: &Connection, id: &str, actor_id: &str) -> Result<(usize, usize, String)> {
    let mut stmt = db.prepare(&format!("{CLAIMS_CITING_SOURCE} ORDER BY claim_id"))?;
    let ids = stmt
        .query_map([id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut shared = 0usize;
    for claim in &ids {
        let has_other: i64 = db.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM claim_evidence WHERE claim_id=?1 AND source_ref<>?2
                 UNION SELECT 1 FROM memory_claim_event_evidence
                   WHERE claim_id=?1 AND source_ref<>?2
                 UNION SELECT 1 FROM memory_claim_relations
                   WHERE (from_claim_id=?1 OR to_claim_id=?1) AND source_ref<>?2
                 UNION SELECT 1 FROM memory_claim_relation_resolutions
                   WHERE (from_claim_id=?1 OR to_claim_id=?1) AND source_ref<>?2
             )",
            params![claim, id],
            |row| row.get(0),
        )?;
        if has_other != 0 {
            shared += 1;
        }
    }
    let clock: i64 = db.query_row(
        "SELECT last_ms FROM memory_claim_clock WHERE id=1",
        [],
        |row| row.get(0),
    )?;
    let mut bytes = format!(
        "mp9c-preview/v1\0{id}\0{actor_id}\0{clock}\0{}\0{shared}",
        ids.len()
    )
    .into_bytes();
    for claim in &ids {
        bytes.extend_from_slice(claim.as_bytes());
        bytes.push(0);
    }
    Ok((ids.len(), shared, sha(&bytes)))
}

/// Stable actor ID recorded for the local, re-authenticated desktop owner.
pub const LOCAL_OWNER_ACTOR: &str = "owner:local";

/// Who authorizes a forget step. `Owner` consumes a fresh re-authentication
/// proof bound to the store's current unlock epoch; `Admin` is the existing
/// trusted admin-credential path. Neither is reachable from MCP clients.
enum Actor<'a> {
    Admin(&'a str),
    Owner(OwnerReauthentication),
}

/// MP-9C (review P1/P2): logical redaction is enforced per source only by the
/// encrypted vault. Plaintext legacy state has no disclosure fence, so a
/// tombstone committed there could race a long legacy read. Refuse instead.
pub(crate) fn require_vault(store: &StateStore) -> Result<()> {
    if store.cipher_key.is_none() {
        return Err(StateError::VaultRequired);
    }
    Ok(())
}

fn resolve(store: &StateStore, db: &Connection, actor: Actor<'_>) -> Result<String> {
    match actor {
        Actor::Admin(token) => owner(db, token),
        Actor::Owner(proof) => {
            if store.cipher_key.is_none() || proof.lease_epoch() != unlock_epoch(store) {
                return Err(StateError::MemoryDenied);
            }
            Ok(LOCAL_OWNER_ACTOR.to_owned())
        }
    }
}

fn fence(store: &StateStore) -> Result<Option<VaultWriterFence>> {
    let root = store.path.parent().ok_or(StateError::UnsafePath)?;
    if store.cipher_key.is_some() && root.join("vault-v1.json").exists() {
        Ok(Some(
            VaultWriterFence::privacy(root).map_err(|_| StateError::Corrupt)?,
        ))
    } else {
        Ok(None)
    }
}

impl StateStore {
    /// Prepare a one-use, ten-minute, owner-bound disclosure of current impact.
    /// Caller must additionally verify local unlocked-session owner intent;
    /// this Rust primitive is deliberately not exposed to clients/MCP.
    pub fn preview_source_forget(
        &self,
        admin_token_sha256: &str,
        source_id: &str,
        reason: &str,
    ) -> Result<SourceForgetPreview> {
        self.preview_forget(Actor::Admin(admin_token_sha256), source_id, reason, None)
    }

    /// As [`Self::preview_source_forget`], also counting vault import records
    /// of the source inside the privacy lock and binding them into the hash.
    pub fn preview_source_forget_with_import_impact(
        &self,
        admin_token_sha256: &str,
        source_id: &str,
        reason: &str,
        import_impact: ImportImpactHook<'_>,
    ) -> Result<SourceForgetPreview> {
        self.preview_forget(
            Actor::Admin(admin_token_sha256),
            source_id,
            reason,
            Some(import_impact),
        )
    }

    /// As [`Self::preview_source_forget_as_owner`], with the import count.
    pub fn preview_source_forget_as_owner_with_import_impact(
        &self,
        owner: OwnerReauthentication,
        source_id: &str,
        reason: &str,
        import_impact: ImportImpactHook<'_>,
    ) -> Result<SourceForgetPreview> {
        self.preview_forget(Actor::Owner(owner), source_id, reason, Some(import_impact))
    }

    /// As [`Self::confirm_source_forget`]; re-counts import records under the
    /// same lock, so an import since the preview invalidates it.
    pub fn confirm_source_forget_with_import_impact(
        &self,
        admin_token_sha256: &str,
        source_id: &str,
        one_time_token: &str,
        preview_sha256: &str,
        import_impact: ImportImpactHook<'_>,
    ) -> Result<SourceForgetProgress> {
        self.confirm_forget(
            Actor::Admin(admin_token_sha256),
            source_id,
            one_time_token,
            preview_sha256,
            Some(import_impact),
        )
    }

    /// As [`Self::confirm_source_forget_as_owner`], with the import re-count.
    pub fn confirm_source_forget_as_owner_with_import_impact(
        &self,
        owner: OwnerReauthentication,
        source_id: &str,
        one_time_token: &str,
        preview_sha256: &str,
        import_impact: ImportImpactHook<'_>,
    ) -> Result<SourceForgetProgress> {
        self.confirm_forget(
            Actor::Owner(owner),
            source_id,
            one_time_token,
            preview_sha256,
            Some(import_impact),
        )
    }

    /// Trusted desktop path: the local owner, freshly re-authenticated in the
    /// current unlock epoch. The returned token must stay in native memory.
    pub fn preview_source_forget_as_owner(
        &self,
        owner: OwnerReauthentication,
        source_id: &str,
        reason: &str,
    ) -> Result<SourceForgetPreview> {
        self.preview_forget(Actor::Owner(owner), source_id, reason, None)
    }

    fn preview_forget(
        &self,
        actor: Actor<'_>,
        source_id: &str,
        reason: &str,
        import_hook: Option<ImportImpactHook<'_>>,
    ) -> Result<SourceForgetPreview> {
        require_vault(self)?;
        if reason.trim().is_empty() || reason.len() > 4096 {
            return Err(StateError::InvalidValue);
        }
        let _privacy = fence(self)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actor = resolve(self, &tx, actor)?;
        source_exists(&tx, source_id)?;
        if source_redaction::source_is_redacted(&tx, source_id)? {
            return Err(StateError::MemoryDenied);
        }
        let full = full_impact(&tx, source_id, &actor, import_hook)?;
        let impact_sha256 = full.sha256.clone();
        let mut token = [0u8; 32];
        getrandom::fill(&mut token).map_err(|_| StateError::Corrupt)?;
        let one_time_token = hex(&token);
        let expires_at_ms = now_ms()?
            .checked_add(EXPIRY_MS)
            .ok_or(StateError::Corrupt)?;
        let record = Intent {
            version: 1,
            source_id: source_id.to_owned(),
            owner_client_id: actor,
            token_sha256: sha(one_time_token.as_bytes()),
            impact_sha256: impact_sha256.clone(),
            reason_sha256: sha(reason.as_bytes()),
            expires_at_ms,
            unlock_epoch: unlock_epoch(self),
        };
        tx.execute(
            "INSERT INTO settings(key,value_json) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value_json=excluded.value_json",
            params![
                format!("{INTENT_PREFIX}{source_id}"),
                serde_json::to_string(&record).map_err(|_| StateError::Corrupt)?
            ],
        )?;
        tx.commit()?;
        Ok(SourceForgetPreview {
            source_id: source_id.to_owned(),
            one_time_token,
            preview_sha256: impact_sha256,
            affected_claims: full.claims,
            shared_claims: full.shared_claims,
            expires_at_ms,
            physical_inventory_complete: false,
            retained_backup_review_required: true,
            import_impact: full.import,
            curated_impact: full.curated,
        })
    }

    /// Atomically consumes the owner token, asserts unchanged evidence and
    /// commits a logical tombstone plus durable *pending* erasure progress.
    /// Never call this silently; UI must show the preview and seek explicit
    /// irreversible owner confirmation. No physical objects/backups are removed.
    pub fn confirm_source_forget(
        &self,
        admin_token_sha256: &str,
        source_id: &str,
        one_time_token: &str,
        preview_sha256: &str,
    ) -> Result<SourceForgetProgress> {
        self.confirm_forget(
            Actor::Admin(admin_token_sha256),
            source_id,
            one_time_token,
            preview_sha256,
            None,
        )
    }

    /// Trusted desktop path; requires a NEW owner re-authentication (the
    /// preview's proof was consumed) in the same unlock epoch as the preview.
    pub fn confirm_source_forget_as_owner(
        &self,
        owner: OwnerReauthentication,
        source_id: &str,
        one_time_token: &str,
        preview_sha256: &str,
    ) -> Result<SourceForgetProgress> {
        self.confirm_forget(
            Actor::Owner(owner),
            source_id,
            one_time_token,
            preview_sha256,
            None,
        )
    }

    fn confirm_forget(
        &self,
        actor: Actor<'_>,
        source_id: &str,
        one_time_token: &str,
        preview_sha256: &str,
        import_hook: Option<ImportImpactHook<'_>>,
    ) -> Result<SourceForgetProgress> {
        require_vault(self)?;
        if !source_id_valid(source_id)
            || one_time_token.len() != 64
            || one_time_token.bytes().any(|b| !b.is_ascii_hexdigit())
        {
            return Err(StateError::InvalidValue);
        }
        let _privacy = fence(self)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actor = resolve(self, &tx, actor)?;
        source_exists(&tx, source_id)?;
        if source_redaction::source_is_redacted(&tx, source_id)? {
            return Err(StateError::MemoryDenied);
        }
        let intent_key = format!("{INTENT_PREFIX}{source_id}");
        let stored: String = tx
            .query_row(
                "SELECT value_json FROM settings WHERE key=?1",
                [&intent_key],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(StateError::MemoryDenied)?;
        let intent: Intent = serde_json::from_str(&stored).map_err(|_| StateError::Corrupt)?;
        if intent.version != 1
            || intent.source_id != source_id
            || intent.owner_client_id != actor
            || intent.token_sha256 != sha(one_time_token.as_bytes())
            || intent.expires_at_ms < now_ms()?
            || intent.unlock_epoch != unlock_epoch(self)
        {
            return Err(StateError::MemoryDenied);
        }
        // Re-counted (claims, import, curated) under the same exclusive
        // privacy lock as the commit, by the exact code the preview used.
        let actual = full_impact(&tx, source_id, &actor, import_hook)?.sha256;
        if actual != intent.impact_sha256 || actual != preview_sha256 {
            return Err(StateError::MemoryDenied);
        }
        let at = source_redaction::commit_redaction(&tx, source_id, &actor, &intent.reason_sha256)?;
        let progress = SourceForgetProgress {
            source_id: source_id.to_owned(),
            owner_client_id: actor,
            confirmed_at_ms: at,
            stage: "pending_independent_backup_reconciliation".to_owned(),
            physical_erase_verified: false,
        };
        tx.execute(
            "INSERT INTO settings(key,value_json) VALUES(?1,?2)",
            params![
                format!("{PROGRESS_PREFIX}{source_id}"),
                serde_json::to_string(&progress).map_err(|_| StateError::Corrupt)?
            ],
        )?;
        tx.execute("DELETE FROM settings WHERE key=?1", [&intent_key])?;
        tx.commit()?;
        Ok(progress)
    }

    /// Durable, intentionally non-sensitive status. Missing or malformed state
    /// is not treated as erased; admin credential is required even for reads.
    pub fn source_forget_progress(
        &self,
        admin_token_sha256: &str,
        source_id: &str,
    ) -> Result<Option<SourceForgetProgress>> {
        if !source_id_valid(source_id) {
            return Err(StateError::InvalidValue);
        }
        let db = self.read_connection()?;
        let actor = owner(&db, admin_token_sha256)?;
        Self::read_progress(&db, &actor, source_id)
    }

    /// Trusted desktop status read for the local owner (encrypted vault only;
    /// the encrypted connection itself re-validates the unlock lease).
    pub fn source_forget_progress_as_owner(
        &self,
        source_id: &str,
    ) -> Result<Option<SourceForgetProgress>> {
        require_vault(self)?;
        if !source_id_valid(source_id) {
            return Err(StateError::InvalidValue);
        }
        let db = self.read_connection()?;
        Self::read_progress(&db, LOCAL_OWNER_ACTOR, source_id)
    }

    fn read_progress(
        db: &Connection,
        actor: &str,
        source_id: &str,
    ) -> Result<Option<SourceForgetProgress>> {
        let value: Option<String> = db
            .query_row(
                "SELECT value_json FROM settings WHERE key=?1",
                [format!("{PROGRESS_PREFIX}{source_id}")],
                |row| row.get(0),
            )
            .optional()?;
        let Some(value) = value else { return Ok(None) };
        let progress: SourceForgetProgress =
            serde_json::from_str(&value).map_err(|_| StateError::Corrupt)?;
        if progress.source_id != source_id
            || progress.owner_client_id != actor
            || progress.physical_erase_verified
            || progress.confirmed_at_ms <= 0
            || progress.stage != "pending_independent_backup_reconciliation"
            || !source_redaction::source_is_redacted(db, source_id)?
        {
            return Err(StateError::Corrupt);
        }
        Ok(Some(progress))
    }
}
