//! A note or link hidden by a forgotten chat stays exactly as it was: publishing
//! holds back staged ops that touch it, and the rest of the draft still applies.
use mind_place_state::{
    AssertionSource, ClientCapability, CnfRecord, CurationProfile, CurationRunStage,
    CurationWriteFence, NewCurationGeneration, NewTopic, SourceDescriptor, SourceKey, SourceScope,
    StageTopicPackage, StagedGenerationReview, StateStore, TopicPackageTarget,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const TOPIC: &str = "topic:v1:lab";
const CLIENT: &str = "client:v1:writer";
const HIDDEN: &str = "lab/entity/hidden";

struct Fixture {
    _dir: tempfile::TempDir,
    db: StateStore,
    path: std::path::PathBuf,
    kept: String,
    forgotten: String,
}

fn cite(source: &str) -> Value {
    json!([{"src": source, "msg": 0, "span": [0, 5],
            "sha": format!("sha256:{:x}", Sha256::digest(b"Title")), "quote": "Title"}])
}

fn record(value: Value) -> CnfRecord {
    serde_json::from_value(value).unwrap()
}

fn note(key: &str, aliases: &[&str], base_rev: i64, source: &str) -> CnfRecord {
    record(
        json!({"op":"upsert","key":key,"kind":"entity","title":format!("Title of {key}"),
        "summary":"Written by the draft","aliases":aliases,"evidence":cite(source),
        "base_rev":base_rev}),
    )
}

fn patch(key: &str, base_rev: i64, source: &str) -> CnfRecord {
    record(
        json!({"op":"patch","key":key,"summary":"Patched by the draft",
                  "evidence":cite(source),"base_rev":base_rev}),
    )
}

fn edge(op: &str, from: &str, to: &str, source: &str) -> CnfRecord {
    record(json!({"op":op,"from":from,"rel":"depends_on","to":to,"evidence":cite(source)}))
}

impl Fixture {
    /// Visible `one`, `two` and `three`; a note (rev 2, alias "Hidden alias")
    /// and a link `one -> two` that cite the chat `forget` later hides.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite3");
        let db = StateStore::open(&path).unwrap();
        let source = |key: &str| {
            db.register_source(&SourceDescriptor {
                provider: "chatgpt",
                source_namespace: "synthetic",
                source_kind: "conversation",
                key: SourceKey::External(key),
            })
            .unwrap()
        };
        let (kept, forgotten) = (source("kept"), source("forgotten"));
        db.create_topic(&NewTopic {
            id: TOPIC,
            slug: "lab",
            name: "Lab",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();
        let fx = Self {
            _dir: dir,
            db,
            path,
            kept,
            forgotten,
        };
        fx.stage(
            "gen:seed",
            &[
                note("lab/entity/one", &["First alias"], 0, &fx.kept),
                note("lab/entity/two", &[], 0, &fx.kept),
                note("lab/entity/three", &[], 0, &fx.kept),
                note(HIDDEN, &["Hidden alias"], 0, &fx.forgotten),
                patch(HIDDEN, 1, &fx.forgotten),
                edge("link", "lab/entity/one", "lab/entity/two", &fx.forgotten),
            ],
        );
        fx.db.publish_generation("gen:seed").unwrap();
        fx
    }

    fn forget(&self, source: &str) {
        let json = json!({"version":1,"source_id":source,"actor_id":"owner",
                          "reason_sha256":"a".repeat(64),"recorded_at_ms":1});
        self.raw()
            .execute(
                "INSERT INTO settings(key,value_json) VALUES (?1,?2)",
                params![
                    format!("privacy:source-redaction:v1:{source}"),
                    json.to_string()
                ],
            )
            .unwrap();
    }

    fn raw(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }

    fn stage(&self, id: &str, records: &[CnfRecord]) {
        self.db
            .create_staged_generation(&NewCurationGeneration {
                id,
                topic_id: TOPIC,
                run_id: &format!("run:{id}"),
                profile: CurationProfile::Detailed,
                asserted_by: AssertionSource::Model,
                model_id: Some("synthetic"),
                base_generation_id: None,
            })
            .unwrap();
        self.db.append_staged_ops(id, "shard-00", records).unwrap();
    }

    /// Stages `records` in a draft package that adds `kept` to the topic.
    fn stage_package(&self, id: &str, records: Vec<CnfRecord>) {
        let hash = format!("{:x}", Sha256::digest(b"synthetic credential"));
        self.db
            .issue_client(CLIENT, "Writer", &hash, &[ClientCapability::Read])
            .unwrap();
        let policy_revision = self
            .db
            .authorize_client_curation(&hash, true)
            .unwrap()
            .unwrap()
            .policy_revision;
        let fence = || CurationWriteFence {
            client_id: CLIENT,
            policy_revision,
            topic_id: TOPIC,
            local_principal: true,
        };
        self.db
            .stage_topic_package(&StageTopicPackage {
                fence: fence(),
                generation_id: id,
                run_id: "run:v1:package",
                target: TopicPackageTarget::Existing { topic_id: TOPIC },
                source_ids: &[self.kept.clone(), self.forgotten.clone()],
                profile: CurationProfile::Detailed,
                model_id: "synthetic",
                plan_json: "{}",
            })
            .unwrap();
        let digest = self
            .db
            .staged_run_snapshot(CLIENT, "run:v1:package")
            .unwrap()
            .digest;
        self.db
            .stage_curation_run_ops(&CurationRunStage {
                fence: fence(),
                run_id: "run:v1:package",
                profile: CurationProfile::Detailed,
                model_id: "synthetic",
                expected_prior_digest: &digest,
                ops_by_shard: &[("shard-00".to_owned(), records)],
            })
            .unwrap();
    }

    /// Everything stored about the hidden note and the hidden link.
    fn hidden_rows(&self) -> Vec<String> {
        let db = self.raw();
        let mut out = Vec::new();
        for sql in [
            "SELECT json_array(current_rev,title,summary,status,generation_id,updated_at_ms)
             FROM curated_nodes WHERE canonical_key='lab/entity/hidden'",
            "SELECT json_array(r.rev,r.title,r.summary) FROM curated_node_revisions r
             WHERE r.canonical_key='lab/entity/hidden' ORDER BY r.rev",
            "SELECT json_array(a.alias) FROM curated_node_aliases a
             JOIN curated_nodes n ON n.id=a.node_id
             WHERE n.canonical_key='lab/entity/hidden' ORDER BY a.alias",
            "SELECT json_array(e.status,e.generation_id,e.updated_at_ms,s.source_ref)
             FROM curated_edges e JOIN curated_edge_evidence_spans s ON s.edge_id=e.id
             JOIN curated_nodes f ON f.id=e.from_node_id
             JOIN curated_nodes t ON t.id=e.to_node_id
             WHERE f.canonical_key='lab/entity/one' AND t.canonical_key='lab/entity/two'",
        ] {
            let mut stmt = db.prepare(sql).unwrap();
            let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
            out.extend(rows.map(Result::unwrap));
        }
        assert_eq!(out.len(), 5, "note, two revisions, alias, link: {out:?}");
        out
    }

    fn has(&self, key: &str) -> bool {
        self.db.get_curated_node(key).unwrap().is_some()
    }

    fn review(&self, id: &str) -> StagedGenerationReview {
        self.db.review_staged_generation(id).unwrap()
    }

    /// Publishes, then replays the log: held-back ops must stay held back.
    fn publish(&self, id: &str) -> (usize, usize) {
        let receipt = self.db.publish_generation(id).unwrap();
        self.db.verify_curated_integrity().unwrap();
        let digest = self.db.curated_projection_digest().unwrap();
        self.db.rebuild_curated_store().unwrap();
        assert_eq!(self.db.curated_projection_digest().unwrap(), digest);
        (receipt.ops_applied, receipt.ops_withheld)
    }
}

/// Every kind of op on the hidden note or link, at the revision that would
/// apply, plus one op that has nothing to do with them.
fn colliding(fx: &Fixture) -> Vec<CnfRecord> {
    let k = &fx.kept;
    vec![
        note(HIDDEN, &[], 2, k),
        note("lab/entity/takes-alias", &["Hidden alias"], 0, k),
        record(
            json!({"op":"supersede","key":"lab/entity/newer","kind":"entity",
            "supersedes":HIDDEN,"title":"Newer","summary":"Newer","evidence":cite(k),
            "base_rev":0}),
        ),
        edge("link", "lab/entity/three", HIDDEN, k),
        edge("link", "lab/entity/one", "lab/entity/two", k),
        edge("unlink", "lab/entity/one", "lab/entity/two", k),
        // These depend on ops above.
        patch("lab/entity/takes-alias", 1, k),
        edge("link", "lab/entity/three", "lab/entity/takes-alias", k),
        edge("link", "lab/entity/newer", "lab/entity/three", k),
        note("lab/entity/fine", &[], 0, k),
    ]
}

#[test]
fn publish_holds_back_every_op_that_touches_a_hidden_record_and_applies_the_rest() {
    let fx = Fixture::new();
    fx.forget(&fx.forgotten);
    let before = fx.hidden_rows();
    fx.stage("gen:draft", &colliding(&fx));

    let review = fx.review("gen:draft");
    assert_eq!(
        (review.total, review.withheld, review.held_back),
        (10, 9, 9)
    );
    assert_eq!((review.conflict_count, review.counts.new), (0, 1));
    assert!(review.can_publish);
    let shown = serde_json::to_string(&review).unwrap();
    assert!(
        !shown.contains("idden") && !shown.contains("takes-alias"),
        "{shown}"
    );

    assert_eq!(fx.publish("gen:draft"), (1, 9));
    assert_eq!(fx.hidden_rows(), before);
    assert!(fx.has("lab/entity/fine"));
    assert!(!fx.has("lab/entity/takes-alias") && !fx.has("lab/entity/newer"));
}

/// The draft was valid when it was staged; the chat is forgotten afterwards.
#[test]
fn a_chat_forgotten_after_staging_is_honoured_by_publish_for_drafts_and_packages() {
    for package in [false, true] {
        let fx = Fixture::new();
        let ops = vec![
            patch(HIDDEN, 2, &fx.kept),
            record(json!({"op":"retire","key":HIDDEN,"evidence":cite(&fx.kept),"base_rev":3})),
            edge("unlink", "lab/entity/one", "lab/entity/two", &fx.kept),
            patch("lab/entity/three", 1, &fx.kept),
        ];
        if package {
            fx.stage_package("gen:draft", ops);
        } else {
            fx.stage("gen:draft", &ops);
        }
        assert_eq!(fx.review("gen:draft").withheld, 0);
        fx.forget(&fx.forgotten);
        let before = fx.hidden_rows();

        let review = fx.review("gen:draft");
        assert_eq!((review.withheld, review.held_back), (3, 3), "{package}");
        assert_eq!(review.is_package, package);
        assert!(review.can_publish);
        assert_eq!(fx.publish("gen:draft"), (1, 3));
        assert_eq!(fx.hidden_rows(), before);
        let three = fx.db.get_curated_node("lab/entity/three").unwrap().unwrap();
        assert_eq!(three.summary, "Patched by the draft");
    }
}

#[test]
fn a_draft_with_nothing_left_changes_nothing() {
    let fx = Fixture::new();
    fx.forget(&fx.forgotten);
    let digest = fx.db.curated_projection_digest().unwrap();
    fx.stage("gen:draft", &[note(HIDDEN, &[], 0, &fx.kept)]);
    let review = fx.review("gen:draft");
    assert_eq!((review.total, review.held_back), (1, 1));
    assert!(!review.can_publish, "there is nothing to accept");
    assert_eq!(fx.publish("gen:draft"), (0, 1));
    assert_eq!(fx.db.curated_projection_digest().unwrap(), digest);
}

/// Ops that build on one left out for citing the forgotten chat go with it.
#[test]
fn a_package_drops_ops_that_build_on_a_withheld_one() {
    let fx = Fixture::new();
    let (k, f) = (&fx.kept, &fx.forgotten);
    fx.stage_package(
        "gen:draft",
        vec![
            // Frees "First alias", which the next note takes.
            record(
                json!({"op":"patch","key":"lab/entity/one","aliases":[],"evidence":cite(f),
                "base_rev":1}),
            ),
            note("lab/entity/takes-first", &["First alias"], 0, k),
            patch("lab/entity/one", 2, k),
            // Replaces `two`, whose next patch counts on that revision.
            record(
                json!({"op":"supersede","key":"lab/entity/two-b","kind":"entity",
                "supersedes":"lab/entity/two","title":"Two B","summary":"Two B",
                "evidence":cite(f),"base_rev":0}),
            ),
            edge("link", "lab/entity/two-b", "lab/entity/three", k),
            edge("link", "lab/entity/two", "lab/entity/three", f),
            edge("unlink", "lab/entity/two", "lab/entity/three", k),
            patch("lab/entity/three", 1, k),
        ],
    );
    fx.forget(f);
    let review = fx.review("gen:draft");
    assert_eq!((review.withheld, review.held_back), (7, 0));
    assert_eq!(review.conflict_count, 0);
    assert_eq!(fx.publish("gen:draft"), (1, 7));
}

#[test]
fn the_submission_snapshot_leaves_hidden_and_out_of_scope_records_out() {
    let fx = Fixture::new();
    let link = |snapshot: &mind_place_state::PublishedTopicSnapshot| {
        snapshot
            .active_edges
            .iter()
            .any(|e| e.0 == "lab/entity/one")
    };
    let all = fx.db.published_topic_curation_snapshot(TOPIC).unwrap();
    assert!(all.nodes_by_key.contains_key(HIDDEN) && link(&all));

    let scope = [fx.kept.clone()].into();
    let scoped = fx
        .db
        .published_topic_curation_snapshot_scoped(TOPIC, SourceScope::Only(&scope))
        .unwrap();
    assert!(!scoped.nodes_by_key.contains_key(HIDDEN) && !link(&scoped));

    fx.forget(&fx.forgotten);
    let after = fx.db.published_topic_curation_snapshot(TOPIC).unwrap();
    assert!(!after.nodes_by_key.contains_key(HIDDEN) && !link(&after));
    assert_eq!(after.nodes_by_key.len(), 3);
}
