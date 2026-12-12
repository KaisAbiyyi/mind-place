//! MP-R1-WP05 / WP05A: the issued-run registry, the open-draft cap and
//! atomic, fenced staging of one run's ops.
//!
//! Who may stage (accepted Amendment A to MP-7MCP-01): an eligible local
//! principal that is enabled and holds the live `read` capability. Eligibility
//! depends on the transport the request arrived on, which state cannot see, so
//! the caller passes it in (`local_principal`) and state re-checks the rest
//! inside every transaction. No per-topic grant is read: the legacy `write` and
//! `admin` bits still confer **zero** write authority, and the
//! `curate_topic:<topic id>` rows of earlier builds are inert. They stay
//! listable and revocable so the owner can see and clear them.
//!
//! The run registry lives in `settings` (`curation:run:v1:<client>:<run>`).
//! A run is the plan this very client was issued; `curation_generations.staged_by_client_id`
//! records which client staged each generation (including draft packages from
//! `topic_propose`), so the per-client cap counts drafts whose run has already
//! left the registry. Pre-v11 generations have `staged_by_client_id = NULL`
//! and are neither counted against the cap nor attributed to a client.
//!
//! The curated op log is append-only (delete/update triggers). Staging only
//! appends; cross-call convergence is therefore computed by the caller against
//! an overlay of the already staged ops, guarded here by an optimistic digest
//! of the staged log.
use crate::clients::{audit, bump_policy};
use crate::curated::{
    append_staged_ops_in_tx, create_staged_generation_in_tx, fetch_generation,
    package_withheld_op_keys, staged_op_records, validate_new_generation,
};
use crate::topics::{
    fetch_topic, next_curated_clock, now_secs, slug_exists, valid_cnf_slug, MembershipStatus,
    Topic, TopicMemberKind, TopicMemberRole, TopicMembership,
};
use crate::{
    source_record, valid_id, valid_text, verify_source_record, AssertionSource, ClientCapability,
    ClientRecord, CnfRecord, CurationGeneration, CurationProfile, GenerationStatus,
    NewCurationGeneration, RecordedCuratedOp, Result, StateError, StateStore,
    MAX_RECORDS_PER_APPEND,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const MAX_CURATION_GRANTS_PER_CLIENT: usize = 64;
pub const MAX_RUNS_PER_CLIENT: usize = 16;
pub const MAX_RUN_PLAN_BYTES: usize = 512 * 1024;
pub const MAX_RUN_STAGED_OPS: usize = 5_000;
/// Maximum number of chats (`source_identities`) an agent may include in one
/// `topic_propose` draft package (Amendment A §4.2).
pub const MAX_PACKAGE_SOURCES: usize = 512;
/// Staged model drafts one client may have waiting for the owner. At the cap a
/// run that would start another draft is refused; no draft is ever evicted,
/// rejected or changed to make room.
pub const MAX_OPEN_DRAFTS_PER_CLIENT: usize = 8;
/// Re-plan epochs of one run. Bounded so the issuer of a draft stays derivable.
const MAX_RUN_EPOCH: u32 = 256;
const GRANT_PREFIX: &str = "curate_topic:";
const RUN_KEY_PREFIX: &str = "curation:run:v1:";

/// The point-in-time write authority of one credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurationWriteAuth {
    pub client_id: String,
    /// Changes on ANY policy mutation of this client; compared to fail closed.
    pub policy_revision: i64,
}

/// The authority a staging transaction re-verifies before it writes.
#[derive(Clone, Copy, Debug)]
pub struct CurationWriteFence<'a> {
    pub client_id: &'a str,
    pub policy_revision: i64,
    pub topic_id: &'a str,
    /// The caller's transport-level eligibility decision (Amendment A L1-L4).
    /// `false` fails the fence whatever the database says.
    pub local_principal: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurationRunRecord {
    pub client_id: String,
    pub run_id: String,
    pub topic_id: String,
    /// The plan exactly as it was issued to this client (opaque to state).
    pub plan_json: String,
    pub generation_id: String,
    /// Bumped when the client re-plans after its previous generation was
    /// published or rejected; run ids are content-derived, so an identical
    /// plan must be able to start a fresh staged generation.
    #[serde(default)]
    pub epoch: u32,
    /// Present when this run belongs to a `topic_propose` draft package:
    /// staging appends directly to this generation instead of deriving one
    /// from `(client_id, run_id, epoch)`.
    #[serde(default)]
    pub package_generation_id: Option<String>,
    pub issued_at_ms: i64,
    pub last_submit_ms: Option<i64>,
    pub submit_count: u64,
    pub staged_ops: u64,
}

#[derive(Clone, Debug)]
pub enum TopicPackageTarget<'a> {
    Existing {
        topic_id: &'a str,
    },
    New {
        id: &'a str,
        slug: &'a str,
        name: &'a str,
        parent_topic_id: Option<&'a str>,
        description: Option<&'a str>,
    },
}

pub struct StageTopicPackage<'a> {
    pub fence: CurationWriteFence<'a>,
    pub generation_id: &'a str,
    pub run_id: &'a str,
    pub target: TopicPackageTarget<'a>,
    pub source_ids: &'a [String],
    pub profile: CurationProfile,
    pub model_id: &'a str,
    pub plan_json: &'a str,
}

#[derive(Clone, Debug)]
pub struct StagedTopicPackage {
    pub generation: CurationGeneration,
    pub topic: Topic,
    pub staged_memberships: Vec<TopicMembership>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct PackageMemberRemovalReceipt {
    pub generation_id: String,
    pub source_id: String,
    pub withheld_ops: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StagedRunRecord {
    pub shard_id: String,
    pub seq: i64,
    pub record: CnfRecord,
}

/// What a run has staged so far, with an optimistic-concurrency digest.
#[derive(Clone, Debug)]
pub struct StagedRunSnapshot {
    pub generation: Option<CurationGeneration>,
    pub records: Vec<StagedRunRecord>,
    pub digest: String,
}

pub struct CurationRunStage<'a> {
    pub fence: CurationWriteFence<'a>,
    pub run_id: &'a str,
    pub profile: CurationProfile,
    pub model_id: &'a str,
    /// `StagedRunSnapshot::digest` the new ops were computed against.
    pub expected_prior_digest: &'a str,
    pub ops_by_shard: &'a [(String, Vec<CnfRecord>)],
}

#[derive(Clone, Debug)]
pub struct CurationRunStageReceipt {
    pub generation_id: String,
    pub created_generation: bool,
    pub accepted_ops: usize,
    pub staged_ops_total: usize,
    pub ops: Vec<RecordedCuratedOp>,
}

/// Deterministic staged-generation id of one client's run (first epoch).
pub fn curation_run_generation_id(client_id: &str, run_id: &str) -> String {
    curation_run_generation_id_for_epoch(client_id, run_id, 0)
}

/// Staged-generation id of one client's run in a given re-plan epoch. Epoch 0
/// is byte-identical to [`curation_run_generation_id`].
pub fn curation_run_generation_id_for_epoch(client_id: &str, run_id: &str, epoch: u32) -> String {
    let mut hash = Sha256::new();
    hash.update(b"mind-place:curation-run-generation:v1\0");
    hash.update((client_id.len() as u64).to_be_bytes());
    hash.update(client_id.as_bytes());
    hash.update((run_id.len() as u64).to_be_bytes());
    hash.update(run_id.as_bytes());
    if epoch > 0 {
        hash.update(b"epoch\0");
        hash.update(epoch.to_be_bytes());
    }
    format!("gen:v1:{}", &format!("{:x}", hash.finalize())[..32])
}

fn run_key(client_id: &str, run_id: &str) -> String {
    format!("{RUN_KEY_PREFIX}{client_id}:{run_id}")
}

fn ops_digest(ops: &[crate::curated::StagedOpRecord]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"mind-place:curation-staged-ops:v1\0");
    hash.update((ops.len() as u64).to_be_bytes());
    for op in ops {
        hash.update((op.shard_id.len() as u64).to_be_bytes());
        hash.update(op.shard_id.as_bytes());
        hash.update(op.seq.to_be_bytes());
        hash.update(op.record_sha256.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

/// L2 of the eligibility rule: an enabled client with the live `read`
/// capability. The rest of the rule belongs to the transport.
fn read_active(db: &Connection, client_id: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(
           SELECT 1 FROM clients c
           JOIN client_capabilities r ON r.client_id=c.id
           WHERE c.id=?1 AND c.state='enabled'
             AND r.capability='read' AND r.revoked_at IS NULL
         )",
        [client_id],
        |r| r.get(0),
    )
    .map_err(StateError::from)
}

fn fence_holds(db: &Connection, fence: &CurationWriteFence<'_>) -> Result<bool> {
    if !fence.local_principal {
        return Ok(false);
    }
    let revision: Option<i64> = db
        .query_row(
            "SELECT policy_revision FROM clients WHERE id=?1",
            [fence.client_id],
            |r| r.get(0),
        )
        .optional()?;
    if revision != Some(fence.policy_revision) {
        return Ok(false);
    }
    read_active(db, fence.client_id)
}

/// Staged model drafts this client has waiting (both regular curation drafts
/// and `topic_propose` packages). Pre-v11 generations have
/// `staged_by_client_id IS NULL` and are not counted.
fn open_draft_count(db: &Connection, client_id: &str) -> Result<usize> {
    let count: i64 = db.query_row(
        "SELECT COUNT(*) FROM curation_generations
         WHERE status='staged' AND staged_by_client_id=?1",
        [client_id],
        |r| r.get(0),
    )?;
    usize::try_from(count).map_err(|_| StateError::Corrupt)
}

fn staged_package_membership_id(generation_id: &str, source_id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"mind-place:staged-pkg-membership:v1\0");
    hash.update((generation_id.len() as u64).to_be_bytes());
    hash.update(generation_id.as_bytes());
    hash.update((source_id.len() as u64).to_be_bytes());
    hash.update(source_id.as_bytes());
    format!("mem:v1:{}", &format!("{:x}", hash.finalize())[..32])
}

fn evict_excess_runs_tx(tx: &Connection, client_id: &str) -> Result<()> {
    let prefix = format!("{RUN_KEY_PREFIX}{client_id}:");
    let mut statement = tx.prepare(
        "SELECT key,value_json FROM settings
         WHERE substr(key,1,?2)=?1",
    )?;
    let mut existing: Vec<(String, i64)> = statement
        .query_map(params![prefix, prefix.len() as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .map(|(key, json)| {
            let issued = serde_json::from_str::<CurationRunRecord>(&json)
                .map(|r| r.issued_at_ms)
                .unwrap_or(0);
            (key, issued)
        })
        .collect();
    drop(statement);
    existing.sort_by_key(|(key, issued)| (*issued, key.clone()));
    let excess = (existing.len() + 1).saturating_sub(MAX_RUNS_PER_CLIENT);
    for (key, _) in existing.into_iter().take(excess) {
        tx.execute("DELETE FROM settings WHERE key=?1", [key])?;
    }
    Ok(())
}

fn load_run(db: &Connection, client_id: &str, run_id: &str) -> Result<Option<CurationRunRecord>> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value_json FROM settings WHERE key=?1",
            [run_key(client_id, run_id)],
            |r| r.get(0),
        )
        .optional()?;
    raw.map(|json| {
        let record: CurationRunRecord =
            serde_json::from_str(&json).map_err(|_| StateError::Corrupt)?;
        if record.client_id != client_id || record.run_id != run_id {
            return Err(StateError::Corrupt);
        }
        Ok(record)
    })
    .transpose()
}

fn store_run(db: &Connection, record: &CurationRunRecord) -> Result<()> {
    let json = serde_json::to_string(record).map_err(|_| StateError::Corrupt)?;
    db.execute(
        "INSERT INTO settings(key,value_json) VALUES (?1,?2)
         ON CONFLICT(key) DO UPDATE SET value_json=excluded.value_json,
           updated_at=unixepoch()",
        params![run_key(&record.client_id, &record.run_id), json],
    )?;
    Ok(())
}

fn now_ms() -> Result<i64> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| StateError::Corrupt)?
        .as_millis();
    i64::try_from(ms).map_err(|_| StateError::Corrupt)
}

impl StateStore {
    /// Trusted unlocked owner code only. Writes one `curate_topic` row for
    /// exactly one existing topic. Since Amendment A the row authorizes
    /// nothing and no integration path creates one; this stays so tests can
    /// reproduce rows left by earlier builds. Returns whether the row became
    /// newly active; re-granting is a no-op.
    pub fn grant_client_curation_topic(&self, client_id: &str, topic_id: &str) -> Result<bool> {
        valid_id(client_id)?;
        valid_id(topic_id)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state: Option<String> = tx
            .query_row("SELECT state FROM clients WHERE id=?1", [client_id], |r| {
                r.get(0)
            })
            .optional()?;
        if !matches!(state.as_deref(), Some("enabled" | "disabled")) {
            return Err(StateError::InvalidValue);
        }
        if fetch_topic(&tx, topic_id)?.is_none() {
            return Err(StateError::InvalidValue);
        }
        let capability = format!("{GRANT_PREFIX}{topic_id}");
        let was_active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM client_capabilities
             WHERE client_id=?1 AND capability=?2 AND revoked_at IS NULL)",
            params![client_id, capability],
            |r| r.get(0),
        )?;
        if was_active {
            return Ok(false);
        }
        let active: i64 = tx.query_row(
            "SELECT count(*) FROM client_capabilities
             WHERE client_id=?1 AND substr(capability,1,?2)=?3 AND revoked_at IS NULL",
            params![client_id, GRANT_PREFIX.len() as i64, GRANT_PREFIX],
            |r| r.get(0),
        )?;
        if active as usize >= MAX_CURATION_GRANTS_PER_CLIENT {
            return Err(StateError::InvalidValue);
        }
        tx.execute(
            "INSERT INTO client_capabilities(client_id,capability,revoked_at)
             VALUES (?1,?2,NULL) ON CONFLICT(client_id,capability)
             DO UPDATE SET revoked_at=NULL,granted_at=unixepoch()",
            params![client_id, capability],
        )?;
        tx.execute(
            "UPDATE clients SET policy_revision=policy_revision+1 WHERE id=?1",
            [client_id],
        )?;
        let policy = bump_policy(&tx, false)?;
        audit(
            &tx,
            Some(client_id),
            "capability_granted",
            Some(ClientCapability::Write),
            policy,
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Revocation takes effect for the very next authorization check and
    /// fences in-flight writes (policy revision and revocation generation
    /// advance). Staged generations are left for the owner to reject.
    pub fn revoke_client_curation_topic(&self, client_id: &str, topic_id: &str) -> Result<bool> {
        valid_id(client_id)?;
        valid_id(topic_id)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE client_capabilities SET revoked_at=unixepoch()
             WHERE client_id=?1 AND capability=?2 AND revoked_at IS NULL",
            params![client_id, format!("{GRANT_PREFIX}{topic_id}")],
        )?;
        if changed == 1 {
            tx.execute(
                "UPDATE clients SET policy_revision=policy_revision+1 WHERE id=?1",
                [client_id],
            )?;
            let policy = bump_policy(&tx, true)?;
            audit(
                &tx,
                Some(client_id),
                "capability_revoked",
                Some(ClientCapability::Write),
                policy,
            )?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    /// Owner inventory of a client's active curation topic grants (sorted).
    pub fn client_curation_topics(&self, client_id: &str) -> Result<Vec<String>> {
        valid_id(client_id)?;
        let db = self.read_connection()?;
        let mut statement = db.prepare(
            "SELECT substr(capability,?2+1) FROM client_capabilities
             WHERE client_id=?1 AND substr(capability,1,?2)=?3 AND revoked_at IS NULL
             ORDER BY capability LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![
                client_id,
                GRANT_PREFIX.len() as i64,
                GRANT_PREFIX,
                (MAX_CURATION_GRANTS_PER_CLIENT + 1) as i64
            ],
            |r| r.get::<_, String>(0),
        )?;
        let topics = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        if topics.len() > MAX_CURATION_GRANTS_PER_CLIENT
            || !topics.iter().all(|t| valid_id(t).is_ok())
        {
            return Err(StateError::Corrupt);
        }
        Ok(topics)
    }

    /// One consistent decision: an eligible local principal
    /// (`local_principal`, decided by the transport) whose credential belongs
    /// to an enabled client holding the live `read` capability. No per-topic
    /// grant and no `write`/`admin` bit is consulted.
    pub fn authorize_client_curation(
        &self,
        token_sha256: &str,
        local_principal: bool,
    ) -> Result<Option<CurationWriteAuth>> {
        if !local_principal {
            return Ok(None);
        }
        let Some(scope) = self.authorize_client_read_scope(token_sha256)? else {
            return Ok(None);
        };
        Ok(Some(CurationWriteAuth {
            client_id: scope.client_id,
            policy_revision: scope.policy_revision,
        }))
    }

    /// Cheap live fence between steps of one write request.
    pub fn curation_write_fence_holds(&self, fence: &CurationWriteFence<'_>) -> Result<bool> {
        valid_id(fence.client_id)?;
        valid_id(fence.topic_id)?;
        let db = self.read_connection()?;
        fence_holds(&db, fence)
    }

    /// Whether this client already has [`MAX_OPEN_DRAFTS_PER_CLIENT`] staged
    /// drafts waiting for the owner.
    pub fn curation_draft_cap_reached(&self, client_id: &str) -> Result<bool> {
        valid_id(client_id)?;
        let db = self.read_connection()?;
        Ok(open_draft_count(&db, client_id)? >= MAX_OPEN_DRAFTS_PER_CLIENT)
    }

    /// The client that staged a draft, for the owner's review screen (its id
    /// and display name; a [`ClientRecord`] carries no credential material),
    /// or `None` for an unknown, pre-v11, or owner-made generation.
    pub fn curation_generation_staged_by(
        &self,
        generation_id: &str,
    ) -> Result<Option<ClientRecord>> {
        valid_id(generation_id)?;
        let issuer = {
            let db = self.read_connection()?;
            let Some(generation) = fetch_generation(&db, generation_id)? else {
                return Ok(None);
            };
            if generation.asserted_by != AssertionSource::Model {
                return Ok(None);
            }
            generation.staged_by_client_id
        };
        match issuer {
            Some(id) => self.client(&id),
            None => Ok(None),
        }
    }

    /// Records the plan a client was just issued so only that client can
    /// stage records for that run. Returns `false` (and writes nothing) for a
    /// caller that is not an eligible local principal with the live `read`
    /// capability, so its planning never touches state. At the open-draft cap
    /// a run that would start another draft is refused with `CuratedLimit`.
    /// Re-issuing the same run keeps its progress counters. The oldest runs
    /// beyond [`MAX_RUNS_PER_CLIENT`] are forgotten (their staged generations
    /// stay for the owner to review or reject).
    pub fn register_curation_run(
        &self,
        client_id: &str,
        local_principal: bool,
        topic_id: &str,
        run_id: &str,
        plan_json: &str,
    ) -> Result<bool> {
        valid_id(client_id)?;
        valid_id(topic_id)?;
        valid_id(run_id)?;
        if plan_json.is_empty() || plan_json.len() > MAX_RUN_PLAN_BYTES {
            return Err(StateError::CuratedLimit);
        }
        if !local_principal {
            return Ok(false);
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !read_active(&tx, client_id)? {
            return Ok(false);
        }
        let mut record = match load_run(&tx, client_id, run_id)? {
            Some(mut existing) => {
                if existing.topic_id != topic_id {
                    return Err(StateError::Corrupt);
                }
                existing.plan_json = plan_json.to_owned();
                // The previous generation of this identical plan was already
                // published or rejected by the owner: start a new one.
                let closed = fetch_generation(&tx, &existing.generation_id)?
                    .is_some_and(|g| g.status != GenerationStatus::Staged);
                if closed {
                    if existing.epoch >= MAX_RUN_EPOCH {
                        return Err(StateError::CuratedLimit);
                    }
                    existing.epoch += 1;
                    existing.generation_id =
                        curation_run_generation_id_for_epoch(client_id, run_id, existing.epoch);
                    existing.issued_at_ms = now_ms()?;
                    existing.last_submit_ms = None;
                    existing.submit_count = 0;
                    existing.staged_ops = 0;
                    existing.package_generation_id = None;
                }
                existing
            }
            None => {
                evict_excess_runs_tx(&tx, client_id)?;
                CurationRunRecord {
                    client_id: client_id.to_owned(),
                    run_id: run_id.to_owned(),
                    topic_id: topic_id.to_owned(),
                    plan_json: plan_json.to_owned(),
                    generation_id: curation_run_generation_id(client_id, run_id),
                    epoch: 0,
                    package_generation_id: None,
                    issued_at_ms: now_ms()?,
                    last_submit_ms: None,
                    submit_count: 0,
                    staged_ops: 0,
                }
            }
        };
        record.client_id = client_id.to_owned();
        let has_draft = fetch_generation(&tx, &record.generation_id)?
            .is_some_and(|g| g.status == GenerationStatus::Staged);
        if !has_draft && open_draft_count(&tx, client_id)? >= MAX_OPEN_DRAFTS_PER_CLIENT {
            return Err(StateError::CuratedLimit);
        }
        store_run(&tx, &record)?;
        tx.commit()?;
        Ok(true)
    }

    /// The run exactly as this client was issued it, or `None` (unknown run
    /// and "issued to another client" are indistinguishable).
    pub fn load_curation_run(
        &self,
        client_id: &str,
        run_id: &str,
    ) -> Result<Option<CurationRunRecord>> {
        valid_id(client_id)?;
        valid_id(run_id)?;
        let db = self.read_connection()?;
        load_run(&db, client_id, run_id)
    }

    /// What this run has staged so far (empty before the first submit).
    pub fn staged_run_snapshot(&self, client_id: &str, run_id: &str) -> Result<StagedRunSnapshot> {
        valid_id(client_id)?;
        valid_id(run_id)?;
        let db = self.read_connection()?;
        let generation = match load_run(&db, client_id, run_id)? {
            Some(run) => fetch_generation(&db, &run.generation_id)?,
            None => None,
        };
        let Some(generation) = generation else {
            return Ok(StagedRunSnapshot {
                generation: None,
                records: Vec::new(),
                digest: ops_digest(&[]),
            });
        };
        let ops = staged_op_records(&db, &generation)?;
        let digest = ops_digest(&ops);
        let records = ops
            .into_iter()
            .map(|op| StagedRunRecord {
                shard_id: op.shard_id,
                seq: op.seq,
                record: op.record,
            })
            .collect();
        Ok(StagedRunSnapshot {
            generation: Some(generation),
            records,
            digest,
        })
    }

    /// Appends already gate-verified ops to the run's staged generation in ONE
    /// transaction that first re-verifies the caller's live authority (client
    /// enabled, `read` active, unchanged policy revision), that a new draft
    /// stays within the open-draft cap, and that the staged log still has the
    /// digest the ops were computed against. Publishing is never reachable
    /// from here.
    pub fn stage_curation_run_ops(
        &self,
        input: &CurationRunStage<'_>,
    ) -> Result<CurationRunStageReceipt> {
        valid_id(input.fence.client_id)?;
        valid_id(input.fence.topic_id)?;
        valid_id(input.run_id)?;
        if input.ops_by_shard.is_empty()
            || input.ops_by_shard.len() > crate::MAX_SHARDS_PER_GENERATION
        {
            return Err(StateError::InvalidValue);
        }
        let mut new_total = 0usize;
        for (shard_id, records) in input.ops_by_shard {
            valid_id(shard_id)?;
            if shard_id.len() > 64 || records.is_empty() {
                return Err(StateError::InvalidValue);
            }
            new_total += records.len();
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Authority is evaluated inside the writer transaction, not only at
        // admission: a revoke/rotate/disable that committed first wins.
        if !fence_holds(&tx, &input.fence)? {
            return Err(StateError::MemoryDenied);
        }
        let mut run =
            load_run(&tx, input.fence.client_id, input.run_id)?.ok_or(StateError::MemoryDenied)?;
        if run.topic_id != input.fence.topic_id {
            return Err(StateError::MemoryDenied);
        }
        let (generation, created, generation_id) = match run.package_generation_id.as_deref() {
            Some(pkg_gen_id) => {
                if run.generation_id != pkg_gen_id {
                    return Err(StateError::Corrupt);
                }
                let existing = fetch_generation(&tx, pkg_gen_id)?.ok_or(StateError::Corrupt)?;
                if existing.topic_id != input.fence.topic_id
                    || existing.status != GenerationStatus::Staged
                    || existing.asserted_by != AssertionSource::Model
                    || existing.profile != input.profile
                    || existing.staged_by_client_id.as_deref() != Some(input.fence.client_id)
                {
                    return Err(StateError::InvalidValue);
                }
                (existing, false, pkg_gen_id.to_owned())
            }
            None => {
                let generation_id = curation_run_generation_id_for_epoch(
                    input.fence.client_id,
                    input.run_id,
                    run.epoch,
                );
                if run.generation_id != generation_id {
                    return Err(StateError::Corrupt);
                }
                let (generation, created) = match fetch_generation(&tx, &generation_id)? {
                    Some(existing) => {
                        if existing.topic_id != input.fence.topic_id
                            || existing.run_id != input.run_id
                            || existing.status != GenerationStatus::Staged
                            || existing.asserted_by != AssertionSource::Model
                            || existing.profile != input.profile
                        {
                            return Err(StateError::InvalidValue);
                        }
                        (existing, false)
                    }
                    None => {
                        // Several runs can be registered below the cap, so the cap is
                        // enforced again where a draft actually comes into being.
                        if open_draft_count(&tx, input.fence.client_id)?
                            >= MAX_OPEN_DRAFTS_PER_CLIENT
                        {
                            return Err(StateError::CuratedLimit);
                        }
                        let new = NewCurationGeneration {
                            id: &generation_id,
                            topic_id: input.fence.topic_id,
                            run_id: input.run_id,
                            profile: input.profile,
                            asserted_by: AssertionSource::Model,
                            model_id: Some(input.model_id),
                            base_generation_id: None,
                        };
                        validate_new_generation(&new)?;
                        (
                            create_staged_generation_in_tx(&tx, &new, Some(input.fence.client_id))?,
                            true,
                        )
                    }
                };
                (generation, created, generation_id)
            }
        };
        let prior = staged_op_records(&tx, &generation)?;
        if ops_digest(&prior) != input.expected_prior_digest {
            return Err(StateError::RevisionConflict);
        }
        if prior.len() + new_total > MAX_RUN_STAGED_OPS {
            return Err(StateError::CuratedLimit);
        }
        let mut recorded = Vec::with_capacity(new_total);
        for (shard_id, records) in input.ops_by_shard {
            for chunk in records.chunks(MAX_RECORDS_PER_APPEND) {
                recorded.extend(append_staged_ops_in_tx(
                    &tx,
                    &generation_id,
                    shard_id,
                    chunk,
                )?);
            }
        }
        run.submit_count += 1;
        run.staged_ops = (prior.len() + recorded.len()) as u64;
        run.last_submit_ms = Some(now_ms()?);
        store_run(&tx, &run)?;
        tx.commit()?;
        Ok(CurationRunStageReceipt {
            generation_id,
            created_generation: created,
            accepted_ops: recorded.len(),
            staged_ops_total: prior.len() + recorded.len(),
            ops: recorded,
        })
    }

    /// Re-plans an existing staged draft package (`proposal_run_id`) under a
    /// newly issued `new_run_id`, keeping the package's staged generation and
    /// consuming no additional open-draft slot.
    pub fn register_curation_package_replan(
        &self,
        client_id: &str,
        local_principal: bool,
        proposal_run_id: &str,
        new_run_id: &str,
        plan_json: &str,
    ) -> Result<bool> {
        valid_id(client_id)?;
        valid_id(proposal_run_id)?;
        valid_id(new_run_id)?;
        if plan_json.is_empty() || plan_json.len() > MAX_RUN_PLAN_BYTES {
            return Err(StateError::CuratedLimit);
        }
        if !local_principal {
            return Ok(false);
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !read_active(&tx, client_id)? {
            return Ok(false);
        }
        let Some(orig) = load_run(&tx, client_id, proposal_run_id)? else {
            return Ok(false);
        };
        let Some(pkg_gen_id) = orig.package_generation_id.clone() else {
            return Ok(false);
        };
        let Some(gen) = fetch_generation(&tx, &pkg_gen_id)? else {
            return Ok(false);
        };
        if gen.status != GenerationStatus::Staged
            || gen.staged_by_client_id.as_deref() != Some(client_id)
        {
            return Ok(false);
        }
        let record = match load_run(&tx, client_id, new_run_id)? {
            Some(mut existing) => {
                if existing.package_generation_id.as_deref() != Some(pkg_gen_id.as_str())
                    || existing.topic_id != orig.topic_id
                {
                    return Err(StateError::Corrupt);
                }
                existing.plan_json = plan_json.to_owned();
                existing
            }
            None => {
                evict_excess_runs_tx(&tx, client_id)?;
                CurationRunRecord {
                    client_id: client_id.to_owned(),
                    run_id: new_run_id.to_owned(),
                    topic_id: orig.topic_id,
                    plan_json: plan_json.to_owned(),
                    generation_id: pkg_gen_id.clone(),
                    epoch: 0,
                    package_generation_id: Some(pkg_gen_id),
                    issued_at_ms: now_ms()?,
                    last_submit_ms: None,
                    submit_count: 0,
                    staged_ops: orig.staged_ops,
                }
            }
        };
        store_run(&tx, &record)?;
        tx.commit()?;
        Ok(true)
    }

    /// Stages one `topic_propose` draft package (generation, optional new staged
    /// topic, staged source memberships, and bound run record) in one IMMEDIATE
    /// transaction (Amendment A §4.1–§4.4).
    pub fn stage_topic_package(&self, input: &StageTopicPackage<'_>) -> Result<StagedTopicPackage> {
        valid_id(input.fence.client_id)?;
        valid_id(input.fence.topic_id)?;
        valid_id(input.generation_id)?;
        valid_id(input.run_id)?;
        if input.plan_json.is_empty() || input.plan_json.len() > MAX_RUN_PLAN_BYTES {
            return Err(StateError::CuratedLimit);
        }
        valid_text(input.model_id)?;
        if input.model_id.trim().len() > 128 || input.model_id.chars().any(char::is_control) {
            return Err(StateError::InvalidValue);
        }
        if input.source_ids.is_empty() || input.source_ids.len() > MAX_PACKAGE_SOURCES {
            return Err(StateError::InvalidValue);
        }
        let mut unique_sources = BTreeSet::new();
        for src in input.source_ids {
            valid_id(src)?;
            if !src.starts_with("src:v1:") {
                return Err(StateError::InvalidValue);
            }
            unique_sources.insert(src.as_str());
        }
        if unique_sources.len() > MAX_PACKAGE_SOURCES {
            return Err(StateError::InvalidValue);
        }

        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !fence_holds(&tx, &input.fence)? {
            return Err(StateError::MemoryDenied);
        }
        if open_draft_count(&tx, input.fence.client_id)? >= MAX_OPEN_DRAFTS_PER_CLIENT {
            return Err(StateError::CuratedLimit);
        }
        if let Some(existing_run) = load_run(&tx, input.fence.client_id, input.run_id)? {
            if fetch_generation(&tx, &existing_run.generation_id)?
                .is_some_and(|g| g.status == GenerationStatus::Staged)
            {
                return Err(StateError::RevisionConflict);
            }
        }

        // Verify every proposed source exists and is NOT redacted; unknown and
        // redacted sources return the identical `InvalidValue` error.
        for src in &unique_sources {
            let saved = tx
                .query_row(
                    "SELECT id,provider,source_namespace,source_kind,key_type,source_key
                     FROM source_identities WHERE id=?1",
                    [src],
                    source_record,
                )
                .optional()?
                .ok_or(StateError::InvalidValue)?;
            verify_source_record(&saved)?;
            if crate::source_redaction::source_is_redacted(&tx, src)? {
                return Err(StateError::InvalidValue);
            }
        }

        if fetch_generation(&tx, input.generation_id)?.is_some() {
            return Err(StateError::InvalidValue);
        }

        let topic = match input.target {
            TopicPackageTarget::Existing { topic_id } => {
                valid_id(topic_id)?;
                if topic_id != input.fence.topic_id {
                    return Err(StateError::InvalidValue);
                }
                fetch_topic(&tx, topic_id)?.ok_or(StateError::InvalidValue)?
            }
            TopicPackageTarget::New {
                id,
                slug,
                name,
                parent_topic_id,
                description,
            } => {
                valid_id(id)?;
                if id != input.fence.topic_id {
                    return Err(StateError::InvalidValue);
                }
                valid_cnf_slug(slug)?;
                valid_text(name)?;
                let trimmed_name = name.trim();
                if trimmed_name.chars().count() > 160 {
                    return Err(StateError::InvalidValue);
                }
                let trimmed_desc = match description {
                    Some(desc) => {
                        valid_text(desc)?;
                        if desc.len() > 4096 {
                            return Err(StateError::InvalidValue);
                        }
                        Some(desc.trim())
                    }
                    None => None,
                };
                if slug_exists(&tx, slug)? {
                    return Err(StateError::TopicSlugConflict);
                }
                let id_exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM topics WHERE id=?1)",
                    [id],
                    |r| r.get(0),
                )?;
                if id_exists {
                    return Err(StateError::InvalidValue);
                }
                if let Some(parent) = parent_topic_id {
                    valid_id(parent)?;
                    if parent == id || fetch_topic(&tx, parent)?.is_none() {
                        return Err(StateError::InvalidValue);
                    }
                }
                let now = now_secs()?;
                tx.execute(
                    "INSERT INTO topics(
                       id,slug,name,parent_topic_id,is_project,work_status,description,
                       created_at,updated_at,lifecycle,proposed_by_generation_id,asserted_by
                     ) VALUES(?1,?2,?3,?4,0,NULL,?5,?6,?6,'staged',?7,'model')",
                    params![
                        id,
                        slug,
                        trimmed_name,
                        parent_topic_id,
                        trimmed_desc,
                        now,
                        input.generation_id,
                    ],
                )?;
                Topic {
                    id: id.to_owned(),
                    slug: slug.to_owned(),
                    name: trimmed_name.to_owned(),
                    parent_topic_id: parent_topic_id.map(str::to_owned),
                    is_project: false,
                    work_status: None,
                    description: trimmed_desc.map(str::to_owned),
                    created_at: now,
                    updated_at: now,
                }
            }
        };

        let mut new_sources = Vec::with_capacity(unique_sources.len());
        for src in &unique_sources {
            let already_active: bool = tx.query_row(
                "SELECT EXISTS(
                   SELECT 1 FROM topic_memberships
                   WHERE topic_id=?1 AND member_kind='source' AND member_id=?2 AND status='active'
                 )",
                params![topic.id, src],
                |r| r.get(0),
            )?;
            if !already_active {
                new_sources.push(*src);
            }
        }
        if matches!(input.target, TopicPackageTarget::Existing { .. }) && new_sources.is_empty() {
            return Err(StateError::InvalidValue);
        }

        let new_gen = NewCurationGeneration {
            id: input.generation_id,
            topic_id: &topic.id,
            run_id: input.run_id,
            profile: input.profile,
            asserted_by: AssertionSource::Model,
            model_id: Some(input.model_id),
            base_generation_id: None,
        };
        validate_new_generation(&new_gen)?;
        let generation =
            create_staged_generation_in_tx(&tx, &new_gen, Some(input.fence.client_id))?;

        let mut staged_memberships = Vec::with_capacity(new_sources.len());
        for src in new_sources {
            let mem_id = staged_package_membership_id(&generation.id, src);
            let clock = next_curated_clock(&tx, generation.created_at_ms)?;
            tx.execute(
                "INSERT INTO topic_memberships (
                   id, topic_id, member_kind, member_id,
                   source_ref, document_uri, curated_node_id, memory_claim_id,
                   role, asserted_by, epistemic_origin,
                   evidence_source_ref, evidence_locator, confidence,
                   status, superseded_by, valid_from_ms, valid_until_ms, recorded_at_ms,
                   staged_generation_id
                 ) VALUES (?1,?2,'source',?3,?3,NULL,NULL,NULL,'member','model','inferred',?3,NULL,NULL,'staged',NULL,?4,NULL,?4,?5)",
                params![mem_id, topic.id, src, clock, generation.id],
            )?;
            staged_memberships.push(TopicMembership {
                id: mem_id,
                topic_id: topic.id.clone(),
                member_kind: TopicMemberKind::Source,
                member_id: src.to_owned(),
                role: TopicMemberRole::Member,
                asserted_by: AssertionSource::Model,
                epistemic_origin: "inferred".to_owned(),
                evidence_source_ref: Some(src.to_owned()),
                evidence_locator: None,
                confidence: None,
                status: MembershipStatus::Staged,
                superseded_by: None,
                valid_from_ms: clock,
                valid_until_ms: None,
                recorded_at_ms: clock,
            });
        }

        evict_excess_runs_tx(&tx, input.fence.client_id)?;
        let record = CurationRunRecord {
            client_id: input.fence.client_id.to_owned(),
            run_id: input.run_id.to_owned(),
            topic_id: topic.id.clone(),
            plan_json: input.plan_json.to_owned(),
            generation_id: generation.id.clone(),
            epoch: 0,
            package_generation_id: Some(generation.id.clone()),
            issued_at_ms: now_ms()?,
            last_submit_ms: None,
            submit_count: 0,
            staged_ops: 0,
        };
        store_run(&tx, &record)?;
        tx.commit()?;
        Ok(StagedTopicPackage {
            generation,
            topic,
            staged_memberships,
        })
    }

    /// Owner-only: removes one staged chat (`source_id`) from a draft package
    /// before publish, marking that staged membership `discarded` and returning
    /// how many staged records in the generation will be withheld because they
    /// cite removed or forgotten chats (Amendment A §4.5, Q10).
    pub fn remove_package_member(
        &self,
        generation_id: &str,
        source_id: &str,
    ) -> Result<PackageMemberRemovalReceipt> {
        valid_id(generation_id)?;
        valid_id(source_id)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let generation = fetch_generation(&tx, generation_id)?.ok_or(StateError::InvalidValue)?;
        if generation.status != GenerationStatus::Staged {
            return Err(StateError::InvalidValue);
        }
        let existing: Option<(String, i64)> = tx
            .query_row(
                "SELECT id, valid_from_ms FROM topic_memberships
                 WHERE staged_generation_id=?1 AND member_kind='source'
                   AND member_id=?2 AND status='staged'",
                params![generation_id, source_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((mem_id, valid_from_ms)) = existing else {
            return Err(StateError::InvalidValue);
        };
        let clock = next_curated_clock(&tx, valid_from_ms)?;
        tx.execute(
            "UPDATE topic_memberships
             SET status='discarded', valid_until_ms=?2
             WHERE id=?1 AND status='staged'",
            params![mem_id, clock],
        )?;
        let withheld_ops = package_withheld_op_keys(&tx, &generation)?.len();
        tx.commit()?;
        Ok(PackageMemberRemovalReceipt {
            generation_id: generation_id.to_owned(),
            source_id: source_id.to_owned(),
            withheld_ops,
        })
    }
}
