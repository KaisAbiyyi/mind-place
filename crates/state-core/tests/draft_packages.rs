//! MP-R1-WP05A Part D (Amendment A decision T, schema v11):
//! staged draft packages, per-reader SQL lifecycle visibility isolation,
//! member removal + publish withhold/rebuild, slug conflict, cap enforcement,
//! rejection/forget, v9/v10->v11 upgrades, and existing/project topic targets.
use mind_place_state::SourceScope;
use mind_place_state::{
    canonical_source_id, AssertionSource, ClientCapability as Cap, CnfRecord, ConstellationQuery,
    CuratedEdgeRel, CuratedEdgesRequest, CuratedNodeKind, CuratedNodeReadRequest,
    CuratedTopicsRequest, CurationProfile, CurationRunStage, CurationWriteFence, EvidenceSpan,
    GenerationStatus, MembershipStatus, NewTopic, NewTopicMembership, SourceDescriptor, SourceKey,
    StageTopicPackage, StagedTopicPackage, StateError, StateStore, TopicIndexRequest,
    TopicMemberKind, TopicMemberRole, TopicPackageTarget, APPLICATION_ID,
    MAX_OPEN_DRAFTS_PER_CLIENT, SCHEMA_VERSION,
};
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;

const CLIENT: &str = "client:v1:writer";
const EXISTING_TOPIC: &str = "topic:v1:existing";

struct Fixture {
    _dir: tempfile::TempDir,
    store: StateStore,
    s1: String,
    s2: String,
    s3: String,
    hash: String,
}

fn hash_of(seed: &str) -> String {
    format!("{:x}", Sha256::digest(seed.as_bytes()))
}

fn upsert(key: &str, title: &str, source: &str) -> CnfRecord {
    CnfRecord::Upsert {
        key: key.into(),
        kind: CuratedNodeKind::Entity,
        title: title.into(),
        summary: format!("Summary for {title}"),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![format!("Alias {title}")],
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

fn link(from: &str, to: &str, source: &str) -> CnfRecord {
    CnfRecord::Link {
        from: from.into(),
        rel: CuratedEdgeRel::RelatedTo,
        to: to.into(),
        evidence: vec![EvidenceSpan {
            src: source.into(),
            msg: 0,
            span: [0, 5],
            sha: format!("sha256:{:x}", Sha256::digest(b"Title")),
            quote: Some("Title".into()),
        }],
        confidence: Some(0.85),
    }
}

fn seed_source(store: &StateStore, conv: &str) -> String {
    store
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "mind-place-chatgpt-archive-v1",
            source_kind: "conversation",
            key: SourceKey::External(conv),
        })
        .unwrap()
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
        store
            .create_topic(&NewTopic {
                id: EXISTING_TOPIC,
                slug: "existing",
                name: "Existing",
                parent_topic_id: None,
                is_project: false,
                work_status: None,
                description: Some("Pre-existing active topic"),
            })
            .unwrap();
        let s1 = seed_source(&store, "conv-1");
        let s2 = seed_source(&store, "conv-2");
        let s3 = seed_source(&store, "conv-3");
        store
            .add_topic_membership(&NewTopicMembership {
                id: "tm:v1:existing-1",
                topic_id: EXISTING_TOPIC,
                member_kind: TopicMemberKind::Source,
                member_id: &s1,
                role: TopicMemberRole::Member,
                asserted_by: AssertionSource::User,
                epistemic_origin: "explicit",
                evidence_source_ref: Some(&s1),
                evidence_locator: None,
                confidence: None,
            })
            .unwrap();
        let hash = hash_of("credential-1");
        store
            .issue_client(CLIENT, "Writer", &hash, &[Cap::Read])
            .unwrap();
        Self {
            _dir: dir,
            store,
            s1,
            s2,
            s3,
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

    fn fence<'a>(&self, topic_id: &'a str) -> CurationWriteFence<'a> {
        CurationWriteFence {
            client_id: CLIENT,
            policy_revision: self.revision(),
            topic_id,
            local_principal: true,
        }
    }

    fn stage_new_package(
        &self,
        gen_id: &str,
        run_id: &str,
        topic_id: &str,
        slug: &str,
        name: &str,
        sources: &[String],
    ) -> StagedTopicPackage {
        self.store
            .stage_topic_package(&StageTopicPackage {
                fence: CurationWriteFence {
                    client_id: CLIENT,
                    policy_revision: self.revision(),
                    topic_id,
                    local_principal: true,
                },
                generation_id: gen_id,
                run_id,
                target: TopicPackageTarget::New {
                    id: topic_id,
                    slug,
                    name,
                    parent_topic_id: None,
                    description: Some("Proposed topic description"),
                },
                source_ids: sources,
                profile: CurationProfile::Brief,
                model_id: "worker",
                plan_json: "{}",
            })
            .unwrap()
    }

    fn stage_ops(&self, topic_id: &str, run_id: &str, ops: Vec<CnfRecord>) {
        let digest = self
            .store
            .staged_run_snapshot(CLIENT, run_id)
            .unwrap()
            .digest;
        self.store
            .stage_curation_run_ops(&CurationRunStage {
                fence: CurationWriteFence {
                    client_id: CLIENT,
                    policy_revision: self.revision(),
                    topic_id,
                    local_principal: true,
                },
                run_id,
                profile: CurationProfile::Brief,
                model_id: "worker",
                expected_prior_digest: &digest,
                ops_by_shard: &[("shard:1".to_owned(), ops)],
            })
            .unwrap();
    }
}

/// P1 + P2 + P4: staging a new-topic draft package keeps the topic, its memberships,
/// and its staged curated nodes absent from EVERY ordinary reader until owner publish.
#[test]
fn p1_p2_p4_staged_package_is_invisible_to_every_reader_until_owner_publish() {
    let f = Fixture::new();
    let topic_id = "topic:v1:staged-new";
    let slug = "staged-new";
    let gen_id = "gen:v1:pkg-1";
    let run_id = "run:v1:pkg-1";

    let staged = f.stage_new_package(
        gen_id,
        run_id,
        topic_id,
        slug,
        "Staged New Topic",
        &[f.s1.clone(), f.s2.clone()],
    );
    f.stage_ops(
        topic_id,
        run_id,
        vec![
            upsert("staged-new/entity/alpha", "Alpha Node", &f.s1),
            upsert("staged-new/entity/beta", "Beta Node", &f.s2),
            link("staged-new/entity/alpha", "staged-new/entity/beta", &f.s1),
        ],
    );

    // Also stage a membership onto EXISTING_TOPIC under another package to verify
    // staged memberships on active topics are invisible to active-topic readers.
    f.store
        .stage_topic_package(&StageTopicPackage {
            fence: f.fence(EXISTING_TOPIC),
            generation_id: "gen:v1:existing-staged",
            run_id: "run:v1:existing-staged",
            target: TopicPackageTarget::Existing {
                topic_id: EXISTING_TOPIC,
            },
            source_ids: std::slice::from_ref(&f.s3),
            profile: CurationProfile::Brief,
            model_id: "worker",
            plan_json: "{}",
        })
        .unwrap();

    // Also stage and reject a package to verify `discarded` topics/memberships stay invisible too.
    f.stage_new_package(
        "gen:v1:discarded",
        "run:v1:discarded",
        "topic:v1:discarded",
        "discarded-topic",
        "Discarded Topic",
        std::slice::from_ref(&f.s3),
    );
    f.store.reject_generation("gen:v1:discarded").unwrap();

    // P2: Every ordinary reader of `topics` and `topic_memberships` sees ZERO staged/discarded rows.
    for hidden_topic in [topic_id, "topic:v1:discarded"] {
        assert!(f.store.get_topic(hidden_topic).unwrap().is_none());
        assert!(f.store.get_project(hidden_topic).unwrap().is_none());
        assert!(matches!(
            f.store.topic_ancestors(hidden_topic),
            Err(StateError::InvalidValue)
        ));
        assert!(f
            .store
            .list_topic_memberships(hidden_topic, false, 50)
            .unwrap()
            .is_empty());
        assert!(f
            .store
            .list_topic_memberships(hidden_topic, true, 50)
            .unwrap()
            .is_empty());
        assert!(matches!(
            f.store.topic_coverage(hidden_topic),
            Err(StateError::InvalidValue)
        ));
        assert!(matches!(
            f.store
                .topic_coverage_scoped(hidden_topic, SourceScope::All),
            Err(StateError::InvalidValue)
        ));
        assert!(matches!(
            f.store.topic_index(
                &TopicIndexRequest {
                    topic: hidden_topic.into(),
                    include_summaries: true,
                    include_superseded: true,
                    kind: None,
                    offset: 0,
                    limit: 50,
                },
                SourceScope::All
            ),
            Err(StateError::InvalidValue)
        ));
        assert!(matches!(
            f.store.curated_node_read(
                &CuratedNodeReadRequest {
                    topic: hidden_topic.into(),
                    key: "staged-new/entity/alpha".into(),
                },
                SourceScope::All
            ),
            Err(StateError::InvalidValue)
        ));
        assert!(matches!(
            f.store.curated_edges(
                &CuratedEdgesRequest {
                    topic: hidden_topic.into(),
                    offset: 0,
                    limit: 50,
                },
                SourceScope::All
            ),
            Err(StateError::InvalidValue)
        ));
        assert!(matches!(
            f.store.published_topic_curation_snapshot(hidden_topic),
            Err(StateError::InvalidValue)
        ));
        assert!(f
            .store
            .list_topic_curated_nodes(hidden_topic, true, 50)
            .unwrap()
            .is_empty());
        assert!(f
            .store
            .list_topic_curated_edges(hidden_topic, true, 50)
            .unwrap()
            .is_empty());
        assert!(matches!(
            f.store.export_topic_markdown(hidden_topic),
            Err(StateError::InvalidValue)
        ));
    }
    assert!(f.store.get_topic_by_slug(slug).unwrap().is_none());
    assert!(f
        .store
        .get_topic_by_slug("discarded-topic")
        .unwrap()
        .is_none());
    let listed = f.store.list_topics(None, false, 50).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, EXISTING_TOPIC);

    // Existing active topic with a staged membership hides the staged membership across readers.
    let existing_mems_active = f
        .store
        .list_topic_memberships(EXISTING_TOPIC, false, 50)
        .unwrap();
    let existing_mems_all = f
        .store
        .list_topic_memberships(EXISTING_TOPIC, true, 50)
        .unwrap();
    assert_eq!(existing_mems_active.len(), 1);
    assert_eq!(existing_mems_all.len(), 1);
    assert_eq!(existing_mems_active[0].member_id, f.s1);
    let active_src_members: Vec<String> = f
        .store
        .topic_source_members(EXISTING_TOPIC, SourceScope::All)
        .unwrap()
        .into_iter()
        .map(|m| m.source_id)
        .collect();
    assert_eq!(active_src_members, vec![f.s1.clone()]);

    // Member-topic inverse lookups hide staged/discarded rows in both active_only=true and false.
    assert!(f
        .store
        .list_member_topics(TopicMemberKind::Source, &f.s2, false, 50)
        .unwrap()
        .is_empty());
    assert!(f
        .store
        .list_member_topics(TopicMemberKind::Source, &f.s2, true, 50)
        .unwrap()
        .is_empty());
    assert!(f
        .store
        .list_member_topics(TopicMemberKind::Source, &f.s3, true, 50)
        .unwrap()
        .is_empty());
    let s1_topics = f
        .store
        .list_member_topics(TopicMemberKind::Source, &f.s1, true, 50)
        .unwrap();
    assert_eq!(s1_topics.len(), 1);
    assert_eq!(s1_topics[0].topic_id, EXISTING_TOPIC);

    // Curated readers and constellation readers also hide everything in staged/discarded topics.
    assert!(f
        .store
        .curated_topics(&CuratedTopicsRequest { limit: 50 }, SourceScope::All)
        .unwrap()
        .topics
        .is_empty());
    assert!(f
        .store
        .get_curated_node("staged-new/entity/alpha")
        .unwrap()
        .is_none());
    assert!(f
        .store
        .curated_node_revisions("staged-new/entity/alpha")
        .unwrap()
        .is_empty());
    let graph = f
        .store
        .constellation_graph(&ConstellationQuery {
            topic_slug: None,
            find: None,
        })
        .unwrap();
    assert!(graph.topics.is_empty());
    assert!(graph.nodes.is_empty());
    assert!(f
        .store
        .constellation_node("staged-new/entity/alpha")
        .unwrap()
        .is_none());

    // Mutators supersede/retract must refuse staged memberships by real ID.
    let staged_tm_id = &staged.staged_memberships[0].id;
    assert!(matches!(
        f.store.retract_topic_membership(staged_tm_id),
        Err(StateError::InvalidValue)
    ));
    assert!(matches!(
        f.store.supersede_topic_membership(
            staged_tm_id,
            &NewTopicMembership {
                id: "tm:v1:sup-staged",
                topic_id,
                member_kind: TopicMemberKind::Source,
                member_id: &staged.staged_memberships[0].member_id,
                role: TopicMemberRole::Primary,
                asserted_by: AssertionSource::User,
                epistemic_origin: "explicit",
                evidence_source_ref: Some(&staged.staged_memberships[0].member_id),
                evidence_locator: None,
                confidence: None,
            },
        ),
        Err(StateError::InvalidValue)
    ));

    // P4: Owner review sees the draft package, and publish activates topic + memberships + curated store.
    let reviews = f.store.staged_generation_reviews(16).unwrap();
    let pkg_review = reviews
        .iter()
        .find(|r| r.generation_id == gen_id)
        .expect("package listed for owner review");
    assert!(pkg_review.topic_is_new);
    assert_eq!(pkg_review.staged_by_display_name.as_deref(), Some("Writer"));

    let receipt = f.store.publish_generation(gen_id).unwrap();
    assert_eq!(receipt.topic_id, topic_id);
    assert_eq!(receipt.ops_applied, 3);
    assert_eq!(receipt.ops_withheld, 0);

    let published_topic = f.store.get_topic(topic_id).unwrap().unwrap();
    assert_eq!(published_topic.slug, slug);
    assert_eq!(
        f.store.get_topic_by_slug(slug).unwrap().unwrap().id,
        topic_id
    );
    let members = f.store.list_topic_memberships(topic_id, false, 50).unwrap();
    assert_eq!(members.len(), 2);
    assert!(f
        .store
        .get_curated_node("staged-new/entity/alpha")
        .unwrap()
        .is_some());
    assert!(f
        .store
        .curated_node_read(
            &CuratedNodeReadRequest {
                topic: slug.into(),
                key: "staged-new/entity/alpha".into(),
            },
            SourceScope::All
        )
        .is_ok());

    // Rebuild produces the identical digest and consistent integrity.
    let rebuilt = f.store.rebuild_curated_store().unwrap();
    assert_eq!(rebuilt.projection_sha256, receipt.projection_sha256);
    assert!(f.store.verify_curated_integrity().unwrap().is_consistent());
}

/// P5: owner removes a chat from the package before publish; review shows withheld ops,
/// publish keeps the removed chat discarded, withholds affected ops (and transitive new keys),
/// activates remaining chats/ops, and rebuild_curated_store preserves the exact same state.
#[test]
fn p5_removing_a_package_member_discards_it_and_withholds_affected_ops_across_publish_and_rebuild()
{
    let f = Fixture::new();
    let topic_id = "topic:v1:pkg-remove";
    let gen_id = "gen:v1:pkg-remove";
    let run_id = "run:v1:pkg-remove";

    f.stage_new_package(
        gen_id,
        run_id,
        topic_id,
        "pkg-remove",
        "Package Remove",
        &[f.s1.clone(), f.s2.clone()],
    );
    f.stage_ops(
        topic_id,
        run_id,
        vec![
            upsert("pkg-remove/entity/kept", "Kept Entity", &f.s1),
            upsert("pkg-remove/entity/removed", "Removed Entity", &f.s2),
            // Links between kept and removed cite f.s1, yet reference removed new key.
            link("pkg-remove/entity/kept", "pkg-remove/entity/removed", &f.s1),
        ],
    );

    let removal = f.store.remove_package_member(gen_id, &f.s2).unwrap();
    assert_eq!(removal.generation_id, gen_id);
    assert_eq!(removal.source_id, f.s2);
    assert_eq!(removal.withheld_ops, 2);

    // Owner review sees removed flag + withheld count yet still allows publish for a package.
    let review = f.store.review_staged_generation(gen_id).unwrap();
    assert!(review.is_package);
    assert!(review.topic_is_new);
    assert!(!review.package_members.is_empty());
    assert!(review.can_publish);
    assert_eq!(review.withheld, 2);
    assert!(review
        .package_members
        .iter()
        .any(|m| m.source_id == f.s2 && m.removed));
    assert!(review
        .package_members
        .iter()
        .any(|m| m.source_id == f.s1 && !m.removed));

    let receipt = f.store.publish_generation(gen_id).unwrap();
    assert_eq!(receipt.ops_withheld, 2);
    assert_eq!(receipt.ops_applied, 1);

    let active_members = f.store.list_topic_memberships(topic_id, false, 50).unwrap();
    assert_eq!(active_members.len(), 1);
    assert_eq!(active_members[0].member_id, f.s1);
    assert!(f
        .store
        .list_member_topics(TopicMemberKind::Source, &f.s2, true, 50)
        .unwrap()
        .is_empty());

    assert!(f
        .store
        .get_curated_node("pkg-remove/entity/kept")
        .unwrap()
        .is_some());
    assert!(f
        .store
        .get_curated_node("pkg-remove/entity/removed")
        .unwrap()
        .is_none());

    // Rebuild keeps withheld ops out and preserves the projection hash.
    let rebuilt = f.store.rebuild_curated_store().unwrap();
    assert_eq!(rebuilt.projection_sha256, receipt.projection_sha256);
    assert!(f.store.verify_curated_integrity().unwrap().is_consistent());
}

/// P6: active topic slug created after staging blocks publish with TopicSlugConflict.
#[test]
fn p6_active_slug_collision_blocks_publish_without_discarding_staged_package() {
    let f = Fixture::new();
    let topic_id = "topic:v1:pkg-slug";
    let gen_id = "gen:v1:pkg-slug";
    f.stage_new_package(
        gen_id,
        "run:v1:pkg-slug",
        topic_id,
        "shared-slug",
        "Staged Shared",
        std::slice::from_ref(&f.s1),
    );
    // An active topic claims the slug first while the package is still staged.
    f.store
        .create_topic(&NewTopic {
            id: "topic:v1:winner",
            slug: "shared-slug",
            name: "Active Winner",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();

    let err = f.store.publish_generation(gen_id).unwrap_err();
    assert!(matches!(err, StateError::TopicSlugConflict));
    assert_eq!(err.code(), "MP_TOPIC_SLUG_CONFLICT");

    // Staged package remains staged and owner-reviewable until rejected.
    let g = f.store.get_generation(gen_id).unwrap().unwrap();
    assert_eq!(g.status, GenerationStatus::Staged);
    assert!(f.store.get_topic(topic_id).unwrap().is_none());

    f.store.reject_generation(gen_id).unwrap();
    assert_eq!(
        f.store.get_generation(gen_id).unwrap().unwrap().status,
        GenerationStatus::Rejected
    );
}

/// P7: open-draft cap of 8 counts both runs and packages; 9th fails and reject frees a slot.
#[test]
fn p7_open_draft_cap_counts_packages_and_runs_and_reject_frees_slot() {
    let f = Fixture::new();
    let mut pkg_gens = Vec::new();
    for i in 0..MAX_OPEN_DRAFTS_PER_CLIENT {
        let gen_id = format!("gen:v1:cap-{i}");
        f.stage_new_package(
            &gen_id,
            &format!("run:v1:cap-{i}"),
            &format!("topic:v1:cap-{i}"),
            &format!("cap-{i}"),
            &format!("Cap {i}"),
            std::slice::from_ref(&f.s1),
        );
        pkg_gens.push(gen_id);
    }
    assert!(f.store.curation_draft_cap_reached(CLIENT).unwrap());
    let refused = f.store.stage_topic_package(&StageTopicPackage {
        fence: f.fence("topic:v1:cap-overflow"),
        generation_id: "gen:v1:cap-overflow",
        run_id: "run:v1:cap-overflow",
        target: TopicPackageTarget::New {
            id: "topic:v1:cap-overflow",
            slug: "cap-overflow",
            name: "Cap Overflow",
            parent_topic_id: None,
            description: None,
        },
        source_ids: std::slice::from_ref(&f.s1),
        profile: CurationProfile::Brief,
        model_id: "worker",
        plan_json: "{}",
    });
    assert!(matches!(refused, Err(StateError::CuratedLimit)));

    f.store.reject_generation(&pkg_gens[0]).unwrap();
    assert!(!f.store.curation_draft_cap_reached(CLIENT).unwrap());
    f.stage_new_package(
        "gen:v1:cap-after",
        "run:v1:cap-after",
        "topic:v1:cap-after",
        "cap-after",
        "Cap After",
        std::slice::from_ref(&f.s1),
    );
    assert!(f.store.curation_draft_cap_reached(CLIENT).unwrap());
}

/// P8: rejecting a package discards its staged topic and memberships cleanly.
#[test]
fn p8_reject_generation_discards_staged_topic_and_memberships() {
    let f = Fixture::new();
    let topic_id = "topic:v1:reject-me";
    let gen_id = "gen:v1:reject-me";
    f.stage_new_package(
        gen_id,
        "run:v1:reject-me",
        topic_id,
        "reject-me",
        "Reject Me",
        &[f.s1.clone(), f.s2.clone()],
    );
    f.store.reject_generation(gen_id).unwrap();

    assert!(f.store.get_topic(topic_id).unwrap().is_none());
    assert!(f.store.get_topic_by_slug("reject-me").unwrap().is_none());
    assert!(f
        .store
        .list_member_topics(TopicMemberKind::Source, &f.s2, true, 50)
        .unwrap()
        .is_empty());
    // Same slug is free to propose again after rejection.
    f.stage_new_package(
        "gen:v1:repropose",
        "run:v1:repropose",
        "topic:v1:repropose",
        "reject-me",
        "Reproposed",
        std::slice::from_ref(&f.s2),
    );
    f.store.publish_generation("gen:v1:repropose").unwrap();
    assert_eq!(
        f.store.get_topic_by_slug("reject-me").unwrap().unwrap().id,
        "topic:v1:repropose"
    );
}

/// P8 (encrypted vault): forgetting/redacting a chat included in a staged package
/// hides the staged topic/memberships from forget preview, withholds its ops on publish,
/// and leaves the remaining package publishable and rebuildable.
#[cfg(feature = "sqlcipher-preview")]
#[test]
fn p8_forgetting_a_chat_in_a_staged_package_withholds_its_ops_and_membership_on_publish() {
    use mind_place_security::SecurityGate;

    let dir = tempfile::tempdir().unwrap();
    let gate = SecurityGate::open(dir.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic p8 redact package secret")
        .unwrap();
    let lease = gate.require_unlocked().unwrap();
    let key = [0x55u8; 32];
    let store =
        StateStore::open_encrypted(dir.path().join("state.sqlite3"), key, &gate, lease).unwrap();

    let s1 = seed_source(&store, "conv-keep");
    let s2 = seed_source(&store, "conv-forget");
    let client_hash = hash_of("local-pkg-writer");
    store
        .issue_client(CLIENT, "Local Writer", &client_hash, &[Cap::Read])
        .unwrap();
    let admin_hash = hash_of("owner-admin");
    store
        .issue_client("client:v1:admin", "Admin", &admin_hash, &[Cap::Admin])
        .unwrap();
    let revision = store
        .authorize_client_curation(&client_hash, true)
        .unwrap()
        .unwrap()
        .policy_revision;

    let topic_id = "topic:v1:pkg-redact";
    let gen_id = "gen:v1:pkg-redact";
    let run_id = "run:v1:pkg-redact";
    store
        .stage_topic_package(&StageTopicPackage {
            fence: CurationWriteFence {
                client_id: CLIENT,
                policy_revision: revision,
                topic_id,
                local_principal: true,
            },
            generation_id: gen_id,
            run_id,
            target: TopicPackageTarget::New {
                id: topic_id,
                slug: "pkg-redact",
                name: "Package Redact",
                parent_topic_id: None,
                description: None,
            },
            source_ids: &[s1.clone(), s2.clone()],
            profile: CurationProfile::Brief,
            model_id: "worker",
            plan_json: "{}",
        })
        .unwrap();
    let digest = store.staged_run_snapshot(CLIENT, run_id).unwrap().digest;
    store
        .stage_curation_run_ops(&CurationRunStage {
            fence: CurationWriteFence {
                client_id: CLIENT,
                policy_revision: revision,
                topic_id,
                local_principal: true,
            },
            run_id,
            profile: CurationProfile::Brief,
            model_id: "worker",
            expected_prior_digest: &digest,
            ops_by_shard: &[(
                "shard:1".to_owned(),
                vec![
                    upsert("pkg-redact/entity/kept", "Kept", &s1),
                    upsert("pkg-redact/entity/gone", "Gone", &s2),
                ],
            )],
        })
        .unwrap();

    // Forget preview for s2 excludes staged topics/memberships (impact = 0).
    let preview = store
        .preview_source_forget(&admin_hash, &s2, "Owner redaction")
        .unwrap();
    assert_eq!(preview.curated_impact.topic_memberships, 0);
    store
        .redact_source(&admin_hash, &s2, "Owner redaction")
        .unwrap();

    let receipt = store.publish_generation(gen_id).unwrap();
    assert_eq!(receipt.ops_withheld, 1);
    assert_eq!(receipt.ops_applied, 1);

    let active_members = store.list_topic_memberships(topic_id, false, 50).unwrap();
    assert_eq!(active_members.len(), 1);
    assert_eq!(active_members[0].member_id, s1);
    assert!(store
        .get_curated_node("pkg-redact/entity/kept")
        .unwrap()
        .is_some());
    assert!(store
        .get_curated_node("pkg-redact/entity/gone")
        .unwrap()
        .is_none());
    let rebuilt = store.rebuild_curated_store().unwrap();
    assert_eq!(rebuilt.projection_sha256, receipt.projection_sha256);
    assert!(store.verify_curated_integrity().unwrap().is_consistent());
}

/// P10: staging against an existing topic or backfilled project topic avoids duplicate
/// active memberships on publish.
#[test]
fn p10_existing_topic_and_backfilled_project_targets_dedup_already_active_members() {
    let f = Fixture::new();
    // Create a project via the project API (backed by an active topic row).
    f.store
        .create_project("proj:v1:p10", "Project Ten")
        .unwrap();
    let proj_topic = f.store.get_topic("proj:v1:p10").unwrap().unwrap();
    assert!(proj_topic.is_project);

    // Stage a package against EXISTING_TOPIC that cites BOTH already-active f.s1 and new f.s2.
    f.store
        .stage_topic_package(&StageTopicPackage {
            fence: f.fence(EXISTING_TOPIC),
            generation_id: "gen:v1:existing-dedup",
            run_id: "run:v1:existing-dedup",
            target: TopicPackageTarget::Existing {
                topic_id: EXISTING_TOPIC,
            },
            source_ids: &[f.s1.clone(), f.s2.clone()],
            profile: CurationProfile::Brief,
            model_id: "worker",
            plan_json: "{}",
        })
        .unwrap();
    let receipt = f.store.publish_generation("gen:v1:existing-dedup").unwrap();
    assert_eq!(receipt.topic_id, EXISTING_TOPIC);

    let mems = f
        .store
        .list_topic_memberships(EXISTING_TOPIC, true, 50)
        .unwrap();
    let active_ids: Vec<String> = mems.iter().map(|m| m.member_id.clone()).collect();
    assert_eq!(active_ids.len(), 2);
    assert!(active_ids.contains(&f.s1) && active_ids.contains(&f.s2));

    // Stage and publish against the project topic.
    f.store
        .stage_topic_package(&StageTopicPackage {
            fence: f.fence(&proj_topic.id),
            generation_id: "gen:v1:proj-pkg",
            run_id: "run:v1:proj-pkg",
            target: TopicPackageTarget::Existing {
                topic_id: &proj_topic.id,
            },
            source_ids: std::slice::from_ref(&f.s3),
            profile: CurationProfile::Brief,
            model_id: "worker",
            plan_json: "{}",
        })
        .unwrap();
    f.store.publish_generation("gen:v1:proj-pkg").unwrap();
    let proj_mems = f
        .store
        .list_topic_memberships(&proj_topic.id, false, 50)
        .unwrap();
    assert_eq!(proj_mems.len(), 1);
    assert_eq!(proj_mems[0].member_id, f.s3);
}

/// P9 (plaintext): v9->v11 and v10->v11 migrations back up the old database, preserve
/// topics, legacy projects, superseded/retracted/active memberships, reopen cleanly, and
/// refuse v12.
#[test]
fn p9_plaintext_v9_and_v10_upgrade_to_v11_with_backup_and_refuse_v12() {
    // Part 1: v9 -> v11 with legacy project backfill
    let dir9 = tempfile::tempdir().unwrap();
    let p9 = dir9.path().join("state.sqlite3");
    {
        let raw = Connection::open(&p9).unwrap();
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
        ] {
            raw.execute_batch(sql).unwrap();
            raw.execute(
                "INSERT INTO schema_migrations(version,checksum) VALUES(?1,?2)",
                params![ver, format!("{:x}", Sha256::digest(sql))],
            )
            .unwrap();
        }
        raw.execute(
            "INSERT INTO projects(id,name) VALUES('proj:v9','Legacy V9 Project')",
            [],
        )
        .unwrap();
        raw.pragma_update(None, "user_version", 9).unwrap();
    }
    let s9 = StateStore::open(&p9).unwrap();
    assert_eq!(
        s9.get_project("proj:v9").unwrap().unwrap().name,
        "Legacy V9 Project"
    );
    assert!(s9.get_topic("proj:v9").unwrap().unwrap().is_project);
    let backups9: Vec<_> = fs::read_dir(dir9.path().join("state-backups"))
        .unwrap()
        .collect();
    assert_eq!(backups9.len(), 1);
    drop(s9);
    assert!(StateStore::open(&p9).is_ok());

    // Part 2: v10 -> v11 with active + superseded + retracted memberships
    let dir10 = tempfile::tempdir().unwrap();
    let p10 = dir10.path().join("state.sqlite3");
    {
        let raw = Connection::open(&p10).unwrap();
        raw.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        raw.pragma_update(None, "foreign_keys", "ON").unwrap();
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
                params![ver, format!("{:x}", Sha256::digest(sql))],
            )
            .unwrap();
        }
        let d_a = SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "ns",
            source_kind: "conversation",
            key: SourceKey::External("a"),
        };
        let d_b = SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "ns",
            source_kind: "conversation",
            key: SourceKey::External("b"),
        };
        let src_a = canonical_source_id(&d_a).unwrap();
        let src_b = canonical_source_id(&d_b).unwrap();
        raw.execute(
            "INSERT INTO source_identities(id,provider,source_namespace,source_kind,key_type,source_key)
             VALUES(?1,'chatgpt','ns','conversation','external','a'),
                   (?2,'chatgpt','ns','conversation','external','b')",
            params![src_a, src_b],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO topics(id,slug,name,is_project,created_at,updated_at)
             VALUES('topic:v10','v10-topic','V10 Topic',0,1,1)",
            [],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO topic_memberships(id,topic_id,member_kind,member_id,source_ref,role,asserted_by,epistemic_origin,evidence_source_ref,status,superseded_by,valid_from_ms,valid_until_ms,recorded_at_ms)
             VALUES('tm:act','topic:v10','source',?1,?1,'primary','user','explicit',?1,'active',NULL,3,NULL,3),
                   ('tm:sup','topic:v10','source',?1,?1,'member','user','explicit',?1,'superseded','tm:act',1,2,1),
                   ('tm:ret','topic:v10','source',?2,?2,'member','user','explicit',?2,'retracted',NULL,1,4,1)",
            params![src_a, src_b],
        )
        .unwrap();
        raw.pragma_update(None, "user_version", 10).unwrap();
    }
    assert_eq!(SCHEMA_VERSION, 11);
    let s10 = StateStore::open(&p10).unwrap();
    assert_eq!(
        s10.list_topic_memberships("topic:v10", false, 50)
            .unwrap()
            .len(),
        1
    );
    let all10 = s10.list_topic_memberships("topic:v10", true, 50).unwrap();
    assert_eq!(all10.len(), 3);
    assert_eq!(
        all10
            .iter()
            .filter(|m| m.status == MembershipStatus::Superseded)
            .count(),
        1
    );
    let backups10: Vec<_> = fs::read_dir(dir10.path().join("state-backups"))
        .unwrap()
        .collect();
    assert_eq!(backups10.len(), 1);
    s10.rebuild_curated_store().unwrap();
    drop(s10);

    // Reopen v11 and verify v12 fails closed with FutureSchema(12).
    assert!(StateStore::open(&p10).is_ok());
    let raw = Connection::open(&p10).unwrap();
    raw.pragma_update(None, "user_version", 12).unwrap();
    drop(raw);
    assert!(matches!(
        StateStore::open(&p10),
        Err(StateError::FutureSchema(12))
    ));
}

/// Review finding 1 (state layer):
/// - `stage_topic_package` on an existing topic where every source is already active
///   must fail without consuming a draft slot or creating an empty generation.
/// - Re-staging an already-open `(client_id, run_id)` returns `RevisionConflict` without
///   stranding or overwriting the open draft.
/// - Even if a client-staged generation ever exists with 0 members and 0 ops, it is listed
///   in `staged_generation_reviews` and rejectable by the owner.
#[test]
fn review_finding_1_no_op_and_duplicate_packages_refused_and_empty_client_draft_stays_rejectable() {
    let f = Fixture::new();

    // All proposed sources are already active on EXISTING_TOPIC -> refused cleanly.
    let noop = f.store.stage_topic_package(&StageTopicPackage {
        fence: f.fence(EXISTING_TOPIC),
        generation_id: "gen:v1:noop-existing",
        run_id: "run:v1:noop-existing",
        target: TopicPackageTarget::Existing {
            topic_id: EXISTING_TOPIC,
        },
        source_ids: std::slice::from_ref(&f.s1),
        profile: CurationProfile::Brief,
        model_id: "worker",
        plan_json: "{}",
    });
    assert!(matches!(noop, Err(StateError::InvalidValue)));
    assert!(f
        .store
        .get_generation("gen:v1:noop-existing")
        .unwrap()
        .is_none());
    assert!(f.store.staged_generation_reviews(16).unwrap().is_empty());

    // Staging with a new chat succeeds, and a duplicate call on the same open run_id conflicts.
    f.store
        .stage_topic_package(&StageTopicPackage {
            fence: f.fence(EXISTING_TOPIC),
            generation_id: "gen:v1:open-pkg-1",
            run_id: "run:v1:shared-existing",
            target: TopicPackageTarget::Existing {
                topic_id: EXISTING_TOPIC,
            },
            source_ids: std::slice::from_ref(&f.s2),
            profile: CurationProfile::Brief,
            model_id: "worker",
            plan_json: "{}",
        })
        .unwrap();
    let dup = f.store.stage_topic_package(&StageTopicPackage {
        fence: f.fence(EXISTING_TOPIC),
        generation_id: "gen:v1:open-pkg-2",
        run_id: "run:v1:shared-existing",
        target: TopicPackageTarget::Existing {
            topic_id: EXISTING_TOPIC,
        },
        source_ids: std::slice::from_ref(&f.s3),
        profile: CurationProfile::Brief,
        model_id: "worker",
        plan_json: "{}",
    });
    assert!(matches!(dup, Err(StateError::RevisionConflict)));
    assert!(f
        .store
        .get_generation("gen:v1:open-pkg-2")
        .unwrap()
        .is_none());
    assert_eq!(
        f.store
            .load_curation_run(CLIENT, "run:v1:shared-existing")
            .unwrap()
            .unwrap()
            .generation_id,
        "gen:v1:open-pkg-1"
    );

    // After owner rejects, the same run_id may be staged again cleanly.
    f.store.reject_generation("gen:v1:open-pkg-1").unwrap();
    f.store
        .stage_topic_package(&StageTopicPackage {
            fence: f.fence(EXISTING_TOPIC),
            generation_id: "gen:v1:open-pkg-2",
            run_id: "run:v1:shared-existing",
            target: TopicPackageTarget::Existing {
                topic_id: EXISTING_TOPIC,
            },
            source_ids: std::slice::from_ref(&f.s3),
            profile: CurationProfile::Brief,
            model_id: "worker",
            plan_json: "{}",
        })
        .unwrap();
    f.store.reject_generation("gen:v1:open-pkg-2").unwrap();

    // Legacy/anomalous client-staged generation with 0 memberships and 0 ops stays visible & rejectable.
    {
        let raw = Connection::open(f.store.path()).unwrap();
        raw.execute(
            "INSERT INTO curation_generations (
               id,topic_id,run_id,profile,asserted_by,model_id,status,created_at_ms,staged_by_client_id
             ) VALUES ('gen:v1:empty-client-draft',?1,'run:v1:empty','brief','model','worker','staged',999999999,?2)",
            params![EXISTING_TOPIC, CLIENT],
        )
        .unwrap();
    }
    let listed = f.store.staged_generation_reviews(16).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].generation_id, "gen:v1:empty-client-draft");
    assert_eq!(listed[0].staged_by_display_name.as_deref(), Some("Writer"));
    let detail = f
        .store
        .review_staged_generation("gen:v1:empty-client-draft")
        .unwrap();
    assert!(!detail.is_package);
    assert!(!detail.can_publish);
    f.store
        .reject_generation("gen:v1:empty-client-draft")
        .unwrap();
    assert!(f.store.staged_generation_reviews(16).unwrap().is_empty());
}

#[test]
fn wp05a_part_b_staged_package_conversations_resolves_visible_members_and_skips_redacted_or_closed()
{
    let f = Fixture::new();
    let gen_id = "gen:v1:pkg-titles";
    f.store
        .stage_topic_package(&StageTopicPackage {
            fence: f.fence("topic:v1:pkg-titles"),
            generation_id: gen_id,
            run_id: "run:v1:pkg-titles",
            target: TopicPackageTarget::New {
                id: "topic:v1:pkg-titles",
                slug: "tax-2026",
                name: "Tax 2026",
                parent_topic_id: None,
                description: None,
            },
            source_ids: &[f.s1.clone(), f.s2.clone()],
            profile: CurationProfile::Brief,
            model_id: "worker",
            plan_json: "{}",
        })
        .unwrap();

    // Active and removed package members both resolve while the generation is staged.
    f.store.remove_package_member(gen_id, &f.s2).unwrap();
    let chats = f.store.staged_package_conversations(gen_id).unwrap();
    assert_eq!(chats.len(), 2);
    let c1 = chats.iter().find(|c| c.source_id == f.s1).unwrap();
    assert_eq!(c1.provider, "chatgpt");
    assert_eq!(c1.conversation_id, "conv-1");
    let c2 = chats.iter().find(|c| c.source_id == f.s2).unwrap();
    assert_eq!(c2.provider, "chatgpt");
    assert_eq!(c2.conversation_id, "conv-2");

    // Unknown and malformed ids return empty without erroring.
    assert!(f
        .store
        .staged_package_conversations("gen:v1:unknown")
        .unwrap()
        .is_empty());
    assert!(f
        .store
        .staged_package_conversations(&"g".repeat(257))
        .unwrap()
        .is_empty());

    // Once rejected (or published), the generation is no longer staged and resolves to empty.
    f.store.reject_generation(gen_id).unwrap();
    assert!(f
        .store
        .staged_package_conversations(gen_id)
        .unwrap()
        .is_empty());
}

#[cfg(feature = "sqlcipher-preview")]
#[test]
fn wp05a_part_b_staged_package_conversations_hides_redacted_source() {
    use mind_place_security::SecurityGate;

    let dir = tempfile::tempdir().unwrap();
    let gate = SecurityGate::open(dir.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic wp05a redact package secret")
        .unwrap();
    let lease = gate.require_unlocked().unwrap();
    let store =
        StateStore::open_encrypted(dir.path().join("state.sqlite3"), [0x66u8; 32], &gate, lease)
            .unwrap();
    let s1 = seed_source(&store, "conv-keep");
    let s2 = seed_source(&store, "conv-forget");
    let client_hash = hash_of("local-pkg-writer-2");
    store
        .issue_client(CLIENT, "Local Writer", &client_hash, &[Cap::Read])
        .unwrap();
    let admin_hash = hash_of("owner-admin-2");
    store
        .issue_client("client:v1:admin", "Admin", &admin_hash, &[Cap::Admin])
        .unwrap();
    let revision = store
        .authorize_client_curation(&client_hash, true)
        .unwrap()
        .unwrap()
        .policy_revision;
    let gen_id = "gen:v1:pkg-titles-enc";
    store
        .stage_topic_package(&StageTopicPackage {
            fence: CurationWriteFence {
                client_id: CLIENT,
                policy_revision: revision,
                topic_id: "topic:v1:pkg-titles-enc",
                local_principal: true,
            },
            generation_id: gen_id,
            run_id: "run:v1:pkg-titles-enc",
            target: TopicPackageTarget::New {
                id: "topic:v1:pkg-titles-enc",
                slug: "tax-enc",
                name: "Tax Enc",
                parent_topic_id: None,
                description: None,
            },
            source_ids: &[s1.clone(), s2.clone()],
            profile: CurationProfile::Brief,
            model_id: "worker",
            plan_json: "{}",
        })
        .unwrap();

    assert_eq!(store.staged_package_conversations(gen_id).unwrap().len(), 2);
    store
        .redact_source(&admin_hash, &s2, "owner forgot chat")
        .unwrap();
    let after = store.staged_package_conversations(gen_id).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].source_id, s1);
}

#[cfg(feature = "sqlcipher-preview")]
#[test]
fn wp05a_part_b_existing_topic_package_keeps_is_package_true_when_all_chats_forgotten() {
    use mind_place_security::SecurityGate;

    let dir = tempfile::tempdir().unwrap();
    let gate = SecurityGate::open(dir.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic wp05a existing topic forget all")
        .unwrap();
    let lease = gate.require_unlocked().unwrap();
    let store =
        StateStore::open_encrypted(dir.path().join("state.sqlite3"), [0x77u8; 32], &gate, lease)
            .unwrap();
    store
        .create_topic(&NewTopic {
            id: EXISTING_TOPIC,
            slug: "existing",
            name: "Existing",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();
    let s1 = seed_source(&store, "conv-only-proposed");
    let client_hash = hash_of("local-pkg-writer-existing");
    store
        .issue_client(CLIENT, "Local Writer", &client_hash, &[Cap::Read])
        .unwrap();
    let admin_hash = hash_of("owner-admin-existing");
    store
        .issue_client("client:v1:admin", "Admin", &admin_hash, &[Cap::Admin])
        .unwrap();
    let revision = store
        .authorize_client_curation(&client_hash, true)
        .unwrap()
        .unwrap()
        .policy_revision;
    let gen_id = "gen:v1:pkg-existing-forgotten";
    let run_id = "run:v1:pkg-existing-forgotten";
    store
        .stage_topic_package(&StageTopicPackage {
            fence: CurationWriteFence {
                client_id: CLIENT,
                policy_revision: revision,
                topic_id: EXISTING_TOPIC,
                local_principal: true,
            },
            generation_id: gen_id,
            run_id,
            target: TopicPackageTarget::Existing {
                topic_id: EXISTING_TOPIC,
            },
            source_ids: std::slice::from_ref(&s1),
            profile: CurationProfile::Brief,
            model_id: "worker",
            plan_json: "{}",
        })
        .unwrap();
    let digest = store.staged_run_snapshot(CLIENT, run_id).unwrap().digest;
    store
        .stage_curation_run_ops(&CurationRunStage {
            fence: CurationWriteFence {
                client_id: CLIENT,
                policy_revision: revision,
                topic_id: EXISTING_TOPIC,
                local_principal: true,
            },
            run_id,
            profile: CurationProfile::Brief,
            model_id: "worker",
            expected_prior_digest: &digest,
            ops_by_shard: &[(
                "shard:1".to_owned(),
                vec![upsert("existing/entity/gone", "Gone", &s1)],
            )],
        })
        .unwrap();

    store
        .redact_source(&admin_hash, &s1, "owner forgot sole proposed chat")
        .unwrap();

    let review = store.review_staged_generation(gen_id).unwrap();
    assert!(review.is_package);
    assert!(!review.topic_is_new);
    assert!(review.package_members.is_empty());
    assert_eq!(review.total, 1);
    assert_eq!(review.withheld, 1);
    assert!(review.can_publish);
}
