//! MP-R1-WP05 / WP05A state layer: write authority from the live `read`
//! capability of an eligible local principal, the per-client run registry,
//! the open-draft cap and fenced staging of ops into one staged generation
//! per run. Synthetic data only.
use mind_place_state::{
    AssertionSource, ClientCapability as Cap, CnfRecord, CuratedNodeKind, CurationProfile,
    CurationRunStage, CurationWriteFence, EvidenceSpan, GenerationStatus, NewTopic,
    NewTopicMembership, SourceDescriptor, SourceKey, StageTopicPackage, StateError, StateStore,
    TopicMemberKind, TopicMemberRole, TopicPackageTarget, APPLICATION_ID,
    MAX_OPEN_DRAFTS_PER_CLIENT, MAX_RUNS_PER_CLIENT,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const TOPIC: &str = "topic:v1:alpha";
const CLIENT: &str = "client:v1:writer";

struct Fixture {
    _dir: tempfile::TempDir,
    store: StateStore,
    source: String,
    hash: String,
}

fn hash_of(seed: &str) -> String {
    format!("{:x}", Sha256::digest(seed.as_bytes()))
}

fn upsert(key: &str, source: &str) -> CnfRecord {
    CnfRecord::Upsert {
        key: key.into(),
        kind: CuratedNodeKind::Entity,
        title: "Title".into(),
        summary: "Summary".into(),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![EvidenceSpan {
            src: source.into(),
            msg: 0,
            span: [0, 5],
            sha: format!("sha256:{:x}", Sha256::digest(b"Title")),
            quote: Some("Title".into()),
        }],
        confidence: Some(0.9),
        base_rev: 0,
    }
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
        store
            .create_topic(&NewTopic {
                id: TOPIC,
                slug: "alpha",
                name: "Alpha",
                parent_topic_id: None,
                is_project: false,
                work_status: None,
                description: None,
            })
            .unwrap();
        let source = store
            .register_source(&SourceDescriptor {
                provider: "chatgpt",
                source_namespace: "mind-place-chatgpt-archive-v1",
                source_kind: "conversation",
                key: SourceKey::External("conv-1"),
            })
            .unwrap();
        store
            .add_topic_membership(&NewTopicMembership {
                id: "tm:v1:0",
                topic_id: TOPIC,
                member_kind: TopicMemberKind::Source,
                member_id: &source,
                role: TopicMemberRole::Member,
                asserted_by: AssertionSource::User,
                epistemic_origin: "explicit",
                evidence_source_ref: Some(&source),
                evidence_locator: None,
                confidence: None,
            })
            .unwrap();
        let hash = hash_of("credential-1");
        store
            .issue_client(CLIENT, "Writer", &hash, &[Cap::Read])
            .unwrap();
        store
            .grant_client_read_sources(CLIENT, std::slice::from_ref(&source))
            .unwrap();
        Self {
            _dir: dir,
            store,
            source,
            hash,
        }
    }

    fn revision(&self) -> i64 {
        self.store
            .authorize_client_curation(&self.hash, true)
            .unwrap()
            .unwrap()
            .policy_revision
    }

    fn stage(
        &self,
        run: &str,
        shard: &str,
        records: Vec<CnfRecord>,
        prior_digest: &str,
    ) -> Result<mind_place_state::CurationRunStageReceipt, StateError> {
        self.store.stage_curation_run_ops(&CurationRunStage {
            fence: CurationWriteFence {
                client_id: CLIENT,
                policy_revision: self.revision(),
                topic_id: TOPIC,
                local_principal: true,
            },
            run_id: run,
            profile: CurationProfile::Brief,
            model_id: "worker",
            expected_prior_digest: prior_digest,
            ops_by_shard: &[(shard.to_owned(), records)],
        })
    }
}

#[test]
fn write_authority_is_the_live_read_capability_of_an_eligible_local_principal() {
    let f = Fixture::new();
    // The transport says no: nothing is authorized and nothing is written,
    // whatever the database holds.
    assert!(f
        .store
        .authorize_client_curation(&f.hash, false)
        .unwrap()
        .is_none());
    assert!(!f
        .store
        .register_curation_run(CLIENT, false, TOPIC, "run:v1:a", "{}")
        .unwrap());
    assert!(f
        .store
        .load_curation_run(CLIENT, "run:v1:a")
        .unwrap()
        .is_none());

    // No `curate_topic` row exists, and none is needed.
    assert!(f.store.client_curation_topics(CLIENT).unwrap().is_empty());
    let auth = f
        .store
        .authorize_client_curation(&f.hash, true)
        .unwrap()
        .unwrap();
    assert_eq!(auth.client_id, CLIENT);
    assert!(f
        .store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:a", "{}")
        .unwrap());

    // Write never stands alone: without `read` there is no write, even with
    // the legacy bits.
    for capability in [Cap::Write, Cap::Admin] {
        f.store
            .set_client_capability(CLIENT, capability, true)
            .unwrap();
    }
    f.store
        .set_client_capability(CLIENT, Cap::Read, false)
        .unwrap();
    assert!(f
        .store
        .authorize_client_curation(&f.hash, true)
        .unwrap()
        .is_none());
    assert!(!f
        .store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:b", "{}")
        .unwrap());

    // A disabled client has no write either.
    f.store
        .set_client_capability(CLIENT, Cap::Read, true)
        .unwrap();
    f.store.set_client_enabled(CLIENT, false).unwrap();
    assert!(f
        .store
        .authorize_client_curation(&f.hash, true)
        .unwrap()
        .is_none());
    assert!(!f
        .store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:b", "{}")
        .unwrap());
}

#[test]
fn rows_left_by_earlier_builds_stay_visible_and_revocable_but_decide_nothing() {
    let f = Fixture::new();
    assert!(f.store.grant_client_curation_topic(CLIENT, TOPIC).unwrap());
    assert!(!f.store.grant_client_curation_topic(CLIENT, TOPIC).unwrap());
    assert_eq!(
        f.store.client_curation_topics(CLIENT).unwrap(),
        vec![TOPIC.to_owned()]
    );
    // The row does not make an ineligible caller eligible.
    assert!(f
        .store
        .authorize_client_curation(&f.hash, false)
        .unwrap()
        .is_none());
    assert!(f.store.revoke_client_curation_topic(CLIENT, TOPIC).unwrap());
    assert!(!f.store.revoke_client_curation_topic(CLIENT, TOPIC).unwrap());
    assert!(f.store.client_curation_topics(CLIENT).unwrap().is_empty());
    assert!(f
        .store
        .authorize_client_curation(&f.hash, true)
        .unwrap()
        .is_some());
}

#[test]
fn runs_belong_to_their_client_and_stage_into_one_generation() {
    let f = Fixture::new();
    assert!(f
        .store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:a", "{\"plan\":1}")
        .unwrap());
    // Another client never sees it.
    let other_hash = hash_of("credential-2");
    f.store
        .issue_client("client:v1:other", "Other", &other_hash, &[Cap::Read])
        .unwrap();
    assert!(f
        .store
        .load_curation_run("client:v1:other", "run:v1:a")
        .unwrap()
        .is_none());

    let empty = f.store.staged_run_snapshot(CLIENT, "run:v1:a").unwrap();
    assert!(empty.generation.is_none());
    let first = f
        .stage(
            "run:v1:a",
            "shard:1",
            vec![upsert("alpha/entity/one", &f.source)],
            &empty.digest,
        )
        .unwrap();
    assert!(first.created_generation);
    assert_eq!(first.accepted_ops, 1);
    assert_eq!(first.staged_ops_total, 1);

    // A concurrent submitter that computed against the same snapshot loses
    // (optimistic concurrency): it must re-read and resubmit.
    let stale = f.stage(
        "run:v1:a",
        "shard:2",
        vec![upsert("alpha/entity/two", &f.source)],
        &empty.digest,
    );
    assert!(matches!(stale, Err(StateError::RevisionConflict)));

    let current = f.store.staged_run_snapshot(CLIENT, "run:v1:a").unwrap();
    assert_eq!(current.records.len(), 1);
    let second = f
        .stage(
            "run:v1:a",
            "shard:2",
            vec![upsert("alpha/entity/two", &f.source)],
            &current.digest,
        )
        .unwrap();
    assert!(!second.created_generation);
    assert_eq!(second.generation_id, first.generation_id);
    assert_eq!(second.staged_ops_total, 2);
    let record = f
        .store
        .load_curation_run(CLIENT, "run:v1:a")
        .unwrap()
        .unwrap();
    assert_eq!((record.submit_count, record.staged_ops), (2, 2));

    // A run this client was never issued cannot be staged into.
    let unknown = f.stage(
        "run:v1:never",
        "shard:1",
        vec![upsert("alpha/entity/x", &f.source)],
        &empty.digest,
    );
    assert!(matches!(unknown, Err(StateError::MemoryDenied)));
}

#[test]
fn staging_rechecks_live_authority_inside_the_writer_transaction() {
    let f = Fixture::new();
    f.store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:a", "{}")
        .unwrap();
    let digest = f
        .store
        .staged_run_snapshot(CLIENT, "run:v1:a")
        .unwrap()
        .digest;
    let stale_fence = CurationWriteFence {
        client_id: CLIENT,
        policy_revision: f.revision(),
        topic_id: TOPIC,
        local_principal: true,
    };
    let stage = |fence: CurationWriteFence<'_>| {
        f.store.stage_curation_run_ops(&CurationRunStage {
            fence,
            run_id: "run:v1:a",
            profile: CurationProfile::Brief,
            model_id: "worker",
            expected_prior_digest: &digest,
            ops_by_shard: &[(
                "shard:1".to_owned(),
                vec![upsert("alpha/entity/x", &f.source)],
            )],
        })
    };
    // Any policy change (here: a read-grant change bumps the revision) after
    // admission denies the write that was admitted under the old revision.
    f.store
        .revoke_client_read_sources(CLIENT, std::slice::from_ref(&f.source))
        .unwrap();
    assert!(!f
        .store
        .curation_write_fence_holds(&CurationWriteFence {
            client_id: stale_fence.client_id,
            policy_revision: stale_fence.policy_revision,
            topic_id: stale_fence.topic_id,
            local_principal: stale_fence.local_principal,
        })
        .unwrap());
    assert!(matches!(stage(stale_fence), Err(StateError::MemoryDenied)));
    assert!(f
        .store
        .staged_run_snapshot(CLIENT, "run:v1:a")
        .unwrap()
        .records
        .is_empty());
}

#[test]
fn replanning_after_the_owner_closes_a_generation_starts_a_new_one_and_old_runs_are_bounded() {
    let f = Fixture::new();
    f.store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:a", "{}")
        .unwrap();
    let digest = f
        .store
        .staged_run_snapshot(CLIENT, "run:v1:a")
        .unwrap()
        .digest;
    let first = f
        .stage(
            "run:v1:a",
            "shard:1",
            vec![upsert("alpha/entity/one", &f.source)],
            &digest,
        )
        .unwrap();
    // Re-registering a run whose generation is still staged keeps it.
    f.store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:a", "{}")
        .unwrap();
    assert_eq!(
        f.store
            .load_curation_run(CLIENT, "run:v1:a")
            .unwrap()
            .unwrap()
            .generation_id,
        first.generation_id
    );

    f.store.reject_generation(&first.generation_id).unwrap();
    // Closed until the client plans again.
    let closed = f.store.staged_run_snapshot(CLIENT, "run:v1:a").unwrap();
    assert_eq!(
        closed.generation.as_ref().map(|g| g.status),
        Some(GenerationStatus::Rejected)
    );
    assert!(matches!(
        f.stage(
            "run:v1:a",
            "shard:1",
            vec![upsert("alpha/entity/two", &f.source)],
            &closed.digest
        ),
        Err(StateError::InvalidValue)
    ));

    f.store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:a", "{}")
        .unwrap();
    let fresh = f.store.staged_run_snapshot(CLIENT, "run:v1:a").unwrap();
    assert!(fresh.generation.is_none());
    let again = f
        .stage(
            "run:v1:a",
            "shard:1",
            vec![upsert("alpha/entity/two", &f.source)],
            &fresh.digest,
        )
        .unwrap();
    assert_ne!(again.generation_id, first.generation_id);
    assert_eq!(again.staged_ops_total, 1);

    // The per-client run registry is bounded; the oldest runs fall out.
    for index in 0..(MAX_RUNS_PER_CLIENT + 4) {
        f.store
            .register_curation_run(CLIENT, true, TOPIC, &format!("run:v1:bulk{index}"), "{}")
            .unwrap();
    }
    let kept = (0..(MAX_RUNS_PER_CLIENT + 4))
        .filter(|index| {
            f.store
                .load_curation_run(CLIENT, &format!("run:v1:bulk{index}"))
                .unwrap()
                .is_some()
        })
        .count();
    assert!(kept <= MAX_RUNS_PER_CLIENT);
    assert!(f
        .store
        .load_curation_run(CLIENT, &format!("run:v1:bulk{}", MAX_RUNS_PER_CLIENT + 3))
        .unwrap()
        .is_some());
}

/// Registers a run and stages one record into it, so it holds an open draft.
fn open_draft(f: &Fixture, run: &str) -> String {
    assert!(f
        .store
        .register_curation_run(CLIENT, true, TOPIC, run, "{}")
        .unwrap());
    let digest = f.store.staged_run_snapshot(CLIENT, run).unwrap().digest;
    f.stage(
        run,
        "shard:1",
        vec![upsert("alpha/entity/one", &f.source)],
        &digest,
    )
    .unwrap()
    .generation_id
}

#[test]
fn a_fence_without_transport_eligibility_never_holds() {
    let f = Fixture::new();
    f.store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:a", "{}")
        .unwrap();
    let fence = CurationWriteFence {
        client_id: CLIENT,
        policy_revision: f.revision(),
        topic_id: TOPIC,
        local_principal: false,
    };
    assert!(!f.store.curation_write_fence_holds(&fence).unwrap());
    let digest = f
        .store
        .staged_run_snapshot(CLIENT, "run:v1:a")
        .unwrap()
        .digest;
    let refused = f.store.stage_curation_run_ops(&CurationRunStage {
        fence,
        run_id: "run:v1:a",
        profile: CurationProfile::Brief,
        model_id: "worker",
        expected_prior_digest: &digest,
        ops_by_shard: &[(
            "shard:1".to_owned(),
            vec![upsert("alpha/entity/x", &f.source)],
        )],
    });
    assert!(matches!(refused, Err(StateError::MemoryDenied)));
}

#[test]
fn the_open_draft_cap_refuses_new_drafts_and_changes_nothing_else() {
    let f = Fixture::new();
    // Registered below the cap, left without a draft: the writer transaction
    // must still refuse it once the cap is reached.
    assert!(f
        .store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:early", "{}")
        .unwrap());
    let drafts: Vec<String> = (0..MAX_OPEN_DRAFTS_PER_CLIENT)
        .map(|index| open_draft(&f, &format!("run:v1:{index}")))
        .collect();
    assert!(f.store.curation_draft_cap_reached(CLIENT).unwrap());

    assert!(matches!(
        f.store
            .register_curation_run(CLIENT, true, TOPIC, "run:v1:more", "{}"),
        Err(StateError::CuratedLimit)
    ));
    assert!(f
        .store
        .load_curation_run(CLIENT, "run:v1:more")
        .unwrap()
        .is_none());
    let digest = f
        .store
        .staged_run_snapshot(CLIENT, "run:v1:early")
        .unwrap()
        .digest;
    assert!(matches!(
        f.stage(
            "run:v1:early",
            "shard:1",
            vec![upsert("alpha/entity/late", &f.source)],
            &digest
        ),
        Err(StateError::CuratedLimit)
    ));
    assert!(f
        .store
        .staged_run_snapshot(CLIENT, "run:v1:early")
        .unwrap()
        .generation
        .is_none());

    // An existing draft is not a new one: it can still be re-planned and fed.
    assert!(f
        .store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:0", "{}")
        .unwrap());
    let current = f.store.staged_run_snapshot(CLIENT, "run:v1:0").unwrap();
    f.stage(
        "run:v1:0",
        "shard:2",
        vec![upsert("alpha/entity/two", &f.source)],
        &current.digest,
    )
    .unwrap();
    // Nothing was evicted, rejected or published to make room.
    for id in &drafts {
        assert_eq!(
            f.store.get_generation(id).unwrap().unwrap().status,
            GenerationStatus::Staged
        );
        let issuer = f.store.curation_generation_staged_by(id).unwrap().unwrap();
        assert_eq!(
            (issuer.id.as_str(), issuer.display_name.as_str()),
            (CLIENT, "Writer")
        );
    }

    // The cap is per client.
    let other_hash = hash_of("credential-2");
    f.store
        .issue_client("client:v1:other", "Other", &other_hash, &[Cap::Read])
        .unwrap();
    assert!(f
        .store
        .register_curation_run("client:v1:other", true, TOPIC, "run:v1:more", "{}")
        .unwrap());

    // The owner deciding one draft frees one slot.
    f.store.reject_generation(&drafts[1]).unwrap();
    assert!(!f.store.curation_draft_cap_reached(CLIENT).unwrap());
    assert!(f
        .store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:more", "{}")
        .unwrap());
}

#[test]
fn a_draft_whose_run_left_the_registry_still_counts_and_stays_attributed() {
    let f = Fixture::new();
    // One draft in a later re-plan epoch, then the rest of the cap.
    let first = open_draft(&f, "run:v1:replanned");
    f.store.reject_generation(&first).unwrap();
    let replanned = open_draft(&f, "run:v1:replanned");
    assert_ne!(replanned, first);
    for index in 1..MAX_OPEN_DRAFTS_PER_CLIENT {
        open_draft(&f, &format!("run:v1:{index}"));
    }
    // Forget every one of those runs.
    f.store
        .reject_generation(&open_draft_id(&f, "run:v1:1"))
        .unwrap();
    for index in 0..MAX_RUNS_PER_CLIENT + 1 {
        f.store
            .register_curation_run(CLIENT, true, TOPIC, &format!("run:v1:bulk{index}"), "{}")
            .unwrap();
    }
    assert!(f
        .store
        .load_curation_run(CLIENT, "run:v1:replanned")
        .unwrap()
        .is_none());
    assert_eq!(
        f.store
            .curation_generation_staged_by(&replanned)
            .unwrap()
            .unwrap()
            .id,
        CLIENT
    );
    // Seven drafts remain; one more reaches the cap again.
    assert!(!f.store.curation_draft_cap_reached(CLIENT).unwrap());
    open_draft(&f, "run:v1:last");
    assert!(f.store.curation_draft_cap_reached(CLIENT).unwrap());
    assert!(f
        .store
        .curation_generation_staged_by("gen:v1:unknown")
        .unwrap()
        .is_none());
}

fn open_draft_id(f: &Fixture, run: &str) -> String {
    f.store
        .load_curation_run(CLIENT, run)
        .unwrap()
        .unwrap()
        .generation_id
}

#[test]
fn disabling_revoking_or_withdrawing_read_fails_a_write_inside_its_transaction() {
    for change in 0..4 {
        let f = Fixture::new();
        f.store
            .register_curation_run(CLIENT, true, TOPIC, "run:v1:a", "{}")
            .unwrap();
        let digest = f
            .store
            .staged_run_snapshot(CLIENT, "run:v1:a")
            .unwrap()
            .digest;
        let admitted = f.revision();
        match change {
            0 => f.store.set_client_enabled(CLIENT, false).unwrap(),
            1 => f.store.revoke_client(CLIENT).unwrap(),
            2 => f
                .store
                .set_client_capability(CLIENT, Cap::Read, false)
                .unwrap(),
            _ => f
                .store
                .rotate_client_hash(CLIENT, &hash_of("credential-rotated"))
                .unwrap(),
        }
        let refused = f.store.stage_curation_run_ops(&CurationRunStage {
            fence: CurationWriteFence {
                client_id: CLIENT,
                policy_revision: admitted,
                topic_id: TOPIC,
                local_principal: true,
            },
            run_id: "run:v1:a",
            profile: CurationProfile::Brief,
            model_id: "worker",
            expected_prior_digest: &digest,
            ops_by_shard: &[(
                "shard:1".to_owned(),
                vec![upsert("alpha/entity/x", &f.source)],
            )],
        });
        assert!(
            matches!(refused, Err(StateError::MemoryDenied)),
            "change {change}"
        );
        assert!(f
            .store
            .staged_run_snapshot(CLIENT, "run:v1:a")
            .unwrap()
            .generation
            .is_none());
    }
}

#[test]
fn staged_by_client_id_counts_packages_and_attributes_without_recomputing() {
    let f = Fixture::new();
    let half = MAX_OPEN_DRAFTS_PER_CLIENT / 2;
    let mut drafts = Vec::new();
    for i in 0..half {
        drafts.push(open_draft(&f, &format!("run:v1:existing-{i}")));
    }
    for i in half..MAX_OPEN_DRAFTS_PER_CLIENT {
        let gen_id = format!("gen:v1:pkg-{i}");
        let pkg_topic = format!("topic:v1:pkg-{i}");
        f.store
            .stage_topic_package(&StageTopicPackage {
                fence: CurationWriteFence {
                    client_id: CLIENT,
                    policy_revision: f.revision(),
                    topic_id: &pkg_topic,
                    local_principal: true,
                },
                generation_id: &gen_id,
                run_id: &format!("run:v1:pkg-{i}"),
                target: TopicPackageTarget::New {
                    id: &pkg_topic,
                    slug: &format!("pkg-{i}"),
                    name: &format!("Package {i}"),
                    parent_topic_id: None,
                    description: None,
                },
                source_ids: std::slice::from_ref(&f.source),
                profile: CurationProfile::Brief,
                model_id: "worker",
                plan_json: "{}",
            })
            .unwrap();
        let issuer = f
            .store
            .curation_generation_staged_by(&gen_id)
            .unwrap()
            .unwrap();
        assert_eq!(issuer.id, CLIENT);
        drafts.push(gen_id);
    }
    assert!(f.store.curation_draft_cap_reached(CLIENT).unwrap());
    let next_pkg = f.store.stage_topic_package(&StageTopicPackage {
        fence: CurationWriteFence {
            client_id: CLIENT,
            policy_revision: f.revision(),
            topic_id: "topic:v1:pkg-overflow",
            local_principal: true,
        },
        generation_id: "gen:v1:pkg-overflow",
        run_id: "run:v1:pkg-overflow",
        target: TopicPackageTarget::New {
            id: "topic:v1:pkg-overflow",
            slug: "pkg-overflow",
            name: "Package overflow",
            parent_topic_id: None,
            description: None,
        },
        source_ids: std::slice::from_ref(&f.source),
        profile: CurationProfile::Brief,
        model_id: "worker",
        plan_json: "{}",
    });
    assert!(matches!(next_pkg, Err(StateError::CuratedLimit)));
    assert!(matches!(
        f.store
            .register_curation_run(CLIENT, true, TOPIC, "run:v1:over", "{}"),
        Err(StateError::CuratedLimit)
    ));

    // Rejecting one package frees one cap slot.
    f.store.reject_generation(&drafts[half]).unwrap();
    assert!(!f.store.curation_draft_cap_reached(CLIENT).unwrap());
    assert!(f
        .store
        .register_curation_run(CLIENT, true, TOPIC, "run:v1:freed", "{}")
        .unwrap());
}

#[test]
fn pre_v11_staged_draft_with_null_owner_is_uncounted_unattributed_and_reviewable() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("state.sqlite3");
    {
        let raw = rusqlite::Connection::open(&db_path).unwrap();
        raw.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        for (ver, sql) in [
            (1, include_str!("../src/schema_v1.sql")),
            (2, include_str!("../src/schema_v2.sql")),
            (3, include_str!("../src/schema_v3.sql")),
            (4, include_str!("../src/schema_v4.sql")),
            (5, include_str!("../src/schema_v5.sql")),
            (6, include_str!("../src/schema_v6.sql")),
            (7, include_str!("../src/schema_v7.sql")),
            (8, include_str!("../src/schema_v8.sql")),
            (9, include_str!("../src/schema_v9.sql")),
            (10, include_str!("../src/schema_v10.sql")),
        ] {
            raw.execute_batch(sql).unwrap();
            raw.execute(
                "INSERT INTO schema_migrations(version,checksum) VALUES(?1,?2)",
                rusqlite::params![ver, format!("{:x}", Sha256::digest(sql))],
            )
            .unwrap();
        }
        raw.pragma_update(None, "user_version", 10).unwrap();
        raw.execute(
            "INSERT INTO topics(id,slug,name,is_project,created_at,updated_at)
             VALUES(?1,'alpha','Alpha',0,1,1)",
            rusqlite::params![TOPIC],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO curation_generations(id,topic_id,run_id,profile,asserted_by,model_id,status,created_at_ms)
             VALUES('gen:v1:pre-v11',?1,'run:v1:legacy','brief','model','worker','staged',10)",
            rusqlite::params![TOPIC],
        )
        .unwrap();
    }

    let store = StateStore::open(&db_path).unwrap();
    store
        .issue_client(
            CLIENT,
            "Legacy Writer",
            &hash_of("credential-1"),
            &[Cap::Read],
        )
        .unwrap();
    let src = store
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "mind-place-chatgpt-archive-v1",
            source_kind: "conversation",
            key: SourceKey::External("legacy-conv"),
        })
        .unwrap();
    store
        .append_staged_ops(
            "gen:v1:pre-v11",
            "shard:1",
            &[upsert("alpha/entity/pre-v11", &src)],
        )
        .unwrap();
    store
        .add_topic_membership(&NewTopicMembership {
            id: "tm:v1:legacy",
            topic_id: TOPIC,
            member_kind: TopicMemberKind::Source,
            member_id: &src,
            role: TopicMemberRole::Member,
            asserted_by: AssertionSource::User,
            epistemic_origin: "explicit",
            evidence_source_ref: Some(&src),
            evidence_locator: None,
            confidence: None,
        })
        .unwrap();
    // Pre-v11 draft has NULL staged_by_client_id -> no client attribution and excluded from cap.
    assert!(store
        .curation_generation_staged_by("gen:v1:pre-v11")
        .unwrap()
        .is_none());
    assert!(!store.curation_draft_cap_reached(CLIENT).unwrap());
    let reviews = store.staged_generation_reviews(16).unwrap();
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0].generation_id, "gen:v1:pre-v11");
    assert_eq!(reviews[0].staged_by_display_name, None);
    let detail = store.review_staged_generation("gen:v1:pre-v11").unwrap();
    assert_eq!(detail.staged_by_display_name, None);
    assert!(!detail.topic_is_new);
    assert!(detail.package_members.is_empty());

    // Client can still open the full 8 post-v11 drafts without pre-v11 counting against it.
    let hash = hash_of("credential-1");
    let revision = store
        .authorize_client_curation(&hash, true)
        .unwrap()
        .unwrap()
        .policy_revision;
    for i in 0..MAX_OPEN_DRAFTS_PER_CLIENT {
        let run = format!("run:v1:v11-{i}");
        assert!(store
            .register_curation_run(CLIENT, true, TOPIC, &run, "{}")
            .unwrap());
        let snap = store.staged_run_snapshot(CLIENT, &run).unwrap();
        store
            .stage_curation_run_ops(&CurationRunStage {
                fence: CurationWriteFence {
                    client_id: CLIENT,
                    policy_revision: revision,
                    topic_id: TOPIC,
                    local_principal: true,
                },
                run_id: &run,
                profile: CurationProfile::Brief,
                model_id: "worker",
                expected_prior_digest: &snap.digest,
                ops_by_shard: &[(
                    "shard:1".into(),
                    vec![upsert(&format!("alpha/entity/v11-{i}"), &src)],
                )],
            })
            .unwrap();
    }
    assert!(store.curation_draft_cap_reached(CLIENT).unwrap());

    // Pre-v11 draft remains publishable (and therefore also rejectable) by the owner.
    let receipt = store.publish_generation("gen:v1:pre-v11").unwrap();
    assert_eq!(receipt.generation_id, "gen:v1:pre-v11");
}
