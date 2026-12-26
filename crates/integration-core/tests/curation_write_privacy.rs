#![cfg(feature = "vault-mcp")]
//! The curation write path treats a note or link hidden by a forgotten chat as
//! if it did not exist: equal requests get equal answers.
//!
//! Every test sends the SAME request to two encrypted vaults with synthetic
//! data. In both, one chat has been forgotten. In `Past::HadNotes` published
//! notes and a link once cited that chat, so they are now hidden; in
//! `Past::NeverHadNotes` they never existed. The caller supplies the same bytes
//! to both, so the answers must be equal.
use mind_place_archive::Capture;
use mind_place_index::{conversation_source_id, vault_archive::VaultCaptureStore, IndexStore};
use mind_place_integration::{
    build_curation_plan, ingest_curation_submissions, mcp, sha256_span_digest, ClientAuthority,
    CurationIngestRequest, CurationPlan, CurationPlanRequest, CurationSubmission, IntegrationCore,
};
use mind_place_security::{vault::CryptoVault, SecurityGate};
use mind_place_state::{
    AssertionSource, ClientCapability, CnfRecord, CurationProfile, NewCurationGeneration, NewTopic,
    NewTopicMembership, StateStore, TopicMemberKind, TopicMemberRole,
};
use serde_json::{json, Value};
use sha2::Digest;

const TOPIC: &str = "topic:v1:vault";
const KEPT: &str = "123e4567-e89b-12d3-a456-426614174002";
const SECRET: &str = "123e4567-e89b-12d3-a456-426614174001";
const EXTRA: &str = "123e4567-e89b-12d3-a456-426614174003";
const HIDDEN: &str = "vault/entity/hidden-note";
const HIDDEN_RETIRED: &str = "vault/entity/hidden-retired";
const HIDDEN_TITLE: &str = "Violet Engine";
const HIDDEN_ALIAS: &str = "VE-9 prototype";

#[derive(Clone, Copy, PartialEq)]
enum Past {
    HadNotes,
    NeverHadNotes,
}

struct World {
    _temp: tempfile::TempDir,
    security: SecurityGate,
    archive: VaultCaptureStore,
    index: IndexStore,
    state: StateStore,
    kept: String,
    secret: String,
    extra: String,
}

fn text_of(conversation: &str) -> &'static str {
    match conversation {
        KEPT => "violet spacecraft kept",
        SECRET => "violet spacecraft secret",
        _ => "violet spacecraft extra",
    }
}

/// Evidence by exact quote; every synthetic message contains "violet" once.
fn cite(source: &str) -> Value {
    json!([{"src": source, "msg": 0, "span": [0, 6],
            "sha": sha256_span_digest("violet"), "quote": "violet"}])
}

fn note(key: &str, title: &str, base_rev: i64, source: &str) -> Value {
    json!({"op":"upsert","key":key,"kind":"entity","title":title,
           "summary":"Synthetic summary","evidence":cite(source),"base_rev":base_rev})
}

impl World {
    /// `forget`: false leaves the chat visible (used for the grant-scope test).
    fn new(past: Past, forget: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let security = SecurityGate::open(temp.path().join("security.json")).unwrap();
        security.initialize(b"synthetic-write-privacy").unwrap();
        let lease = security.require_unlocked().unwrap();
        let (vault, _recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
        let root = temp.path().join("vault");
        manifest.persist_new(&root).unwrap();
        let archive = VaultCaptureStore::open(&root, vault, &security, lease).unwrap();
        for id in [KEPT, SECRET, EXTRA] {
            let capture: Capture = serde_json::from_value(json!({
                "schema_version": 1, "provider": "chatgpt", "conversation_id": id,
                "source_url": format!("https://chatgpt.com/c/{id}"),
                "title": format!("Synthetic {id}"),
                "captured_at": "2026-12-01T10:00:00Z", "capture_method": "manual-dom",
                "completeness": "partial", "warnings": [],
                "messages": [{"id": "m0", "role": "user", "text": text_of(id),
                              "format": "plain", "attachments": []}]
            }))
            .unwrap();
            archive.save(capture).unwrap();
        }
        let state = archive.open_state_store().unwrap();
        let index = archive.open_index_store().unwrap();
        index
            .sync_vault_with_check(&archive, &state, || Ok(()))
            .unwrap();
        let world = Self {
            _temp: temp,
            security,
            archive,
            index,
            state,
            kept: conversation_source_id("chatgpt", KEPT).unwrap(),
            secret: conversation_source_id("chatgpt", SECRET).unwrap(),
            extra: conversation_source_id("chatgpt", EXTRA).unwrap(),
        };
        world.seed(past);
        if forget {
            world.forget();
        }
        world
    }

    fn forget(&self) {
        let world = self;
        let admin = ClientAuthority::new(&world.state, &world.security)
            .issue("Owner", &[ClientCapability::Admin])
            .unwrap();
        let hash = format!("{:x}", sha2::Sha256::digest(admin.credential().as_bytes()));
        world
            .state
            .redact_source(&hash, &world.secret, "Owner redaction")
            .unwrap();
        assert!(world.state.get_curated_node(HIDDEN).unwrap().is_none());
        // The index prunes the forgotten chat, as the app does after a forget.
        world
            .index
            .sync_vault_with_check(&world.archive, &world.state, || Ok(()))
            .unwrap();
    }

    fn seed(&self, past: Past) {
        self.state
            .create_topic(&NewTopic {
                id: TOPIC,
                slug: "vault",
                name: "Vault",
                parent_topic_id: None,
                is_project: false,
                work_status: None,
                description: None,
            })
            .unwrap();
        for (i, source) in [&self.kept, &self.secret].into_iter().enumerate() {
            self.state
                .add_topic_membership(&NewTopicMembership {
                    id: &format!("tm:v1:{i}"),
                    topic_id: TOPIC,
                    member_kind: TopicMemberKind::Source,
                    member_id: source,
                    role: TopicMemberRole::Member,
                    asserted_by: AssertionSource::User,
                    epistemic_origin: "explicit",
                    evidence_source_ref: Some(source),
                    evidence_locator: None,
                    confidence: None,
                })
                .unwrap();
        }
        let mut records = vec![
            note("vault/entity/one", "Visible one", 0, &self.kept),
            note("vault/entity/two", "Visible two", 0, &self.kept),
        ];
        if past == Past::HadNotes {
            let mut hidden = note(HIDDEN, HIDDEN_TITLE, 0, &self.secret);
            hidden["aliases"] = json!([HIDDEN_ALIAS]);
            records.extend([
                hidden,
                json!({"op":"patch","key":HIDDEN,"summary":"Second revision",
                       "evidence":cite(&self.secret),"base_rev":1}),
                note(HIDDEN_RETIRED, "Retired engine", 0, &self.secret),
                json!({"op":"retire","key":HIDDEN_RETIRED,
                       "evidence":cite(&self.secret),"base_rev":1}),
                // A hidden link between two notes that stay visible.
                json!({"op":"link","from":"vault/entity/one","rel":"depends_on",
                       "to":"vault/entity/two","evidence":cite(&self.secret)}),
            ]);
        }
        let records: Vec<CnfRecord> = records
            .into_iter()
            .map(|r| serde_json::from_value(r).unwrap())
            .collect();
        self.state
            .create_staged_generation(&NewCurationGeneration {
                id: "gen:v1:seed",
                topic_id: TOPIC,
                run_id: "run:v1:seed",
                profile: CurationProfile::Detailed,
                asserted_by: AssertionSource::Model,
                model_id: Some("synthetic"),
                base_generation_id: None,
            })
            .unwrap();
        self.state
            .append_staged_ops("gen:v1:seed", "shard-001", &records)
            .unwrap();
        self.state.publish_generation("gen:v1:seed").unwrap();
    }

    fn core(&self) -> IntegrationCore<'_> {
        IntegrationCore::new_vault(&self.archive, &self.index, &self.security)
    }

    fn app(&self, name: &str) -> String {
        ClientAuthority::new(&self.state, &self.security)
            .issue(name, &[ClientCapability::Read])
            .unwrap()
            .credential()
            .to_owned()
    }

    /// One MCP call; `(status, structured content or error body)`.
    fn call(&self, credential: &str, tool: &str, arguments: Value) -> (u16, Value) {
        let reply = mcp::dispatch(
            &self.core(),
            &self.state,
            mcp::Tier::Local,
            credential,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                   "params":{"name":tool,"arguments":arguments}}),
            mcp::CLAUDE_LEGACY,
            None,
            None,
        );
        let body = reply.body.unwrap_or(Value::Null);
        let content = &body["result"]["structuredContent"];
        let value = if content.is_null() {
            body.clone()
        } else {
            content.clone()
        };
        (reply.status, value)
    }

    /// Submits `records` as a fresh local app with its own run.
    fn submit(&self, records: &[Value]) -> (u16, Value) {
        let app = self.app("Writer");
        let (status, plan) = self.call(
            &app,
            "curation_plan",
            json!({"topic":"vault","include_covered":true}),
        );
        assert_eq!(status, 200, "{plan}");
        let lines: Vec<String> = records.iter().map(Value::to_string).collect();
        self.call(
            &app,
            "curation_submit",
            json!({"run_id":plan["run_id"],"shard_id":plan["shards"][0]["shard_id"],
                   "records":lines}),
        )
    }

    fn owner_plan(&self, scope: Option<&[String]>) -> CurationPlan {
        build_curation_plan(
            &self.core(),
            &self.state,
            &CurationPlanRequest {
                topic: "vault".into(),
                source_ids: None,
                include_covered: true,
                profile: Some(CurationProfile::Brief),
                max_msgs_per_shard: 40,
                max_chars_per_shard: 32_000,
                max_shards: 64,
                proposal: None,
            },
            &mut || Ok(()),
            &mut mind_place_index::AuthorityVisibility(&self.state),
            scope,
        )
        .unwrap()
    }

    /// The in-process ingest function (no production caller today).
    fn ingest(&self, scope: Option<Vec<String>>, record: &Value) -> Value {
        let plan = self.owner_plan(scope.as_deref());
        let shard_id = plan.shards[0].shard_id.clone();
        let receipt = ingest_curation_submissions(
            &self.core(),
            &self.state,
            &CurationIngestRequest {
                plan,
                generation_id: "gen:v1:writer".into(),
                asserted_by: AssertionSource::Model,
                model_id: Some("synthetic".into()),
                base_generation_id: None,
                publish: false,
                caller_scope: scope,
                submissions: vec![CurationSubmission {
                    shard_id,
                    lines: vec![record.to_string()],
                }],
            },
        )
        .unwrap();
        serde_json::to_value(receipt).unwrap()
    }
}

/// Drops the per-vault random ids and the envelope; keeps everything else.
fn plain(mut value: Value) -> Value {
    if let Some(map) = value.as_object_mut() {
        for key in ["_mp_boundary", "run_id", "generation_id"] {
            map.remove(key);
        }
    }
    value
}

/// Same records to both vaults; panics with both answers when they differ.
fn assert_same_answer(records: impl Fn(&World) -> Vec<Value>) {
    let answer = |past| {
        let world = World::new(past, true);
        let (status, value) = world.submit(&records(&world));
        (status, plain(value))
    };
    let hidden = answer(Past::HadNotes);
    let never = answer(Past::NeverHadNotes);
    assert_eq!(hidden, never, "left: hidden record, right: never existed");
}

/// Control: the comparison itself is quiet when nothing hidden is touched, for
/// an accepted note, a rejected patch, a conflict and a forgotten citation.
#[test]
fn control_requests_that_touch_nothing_hidden_get_equal_answers() {
    assert_same_answer(|w| {
        vec![
            note("vault/entity/fresh", "Fresh", 0, &w.kept),
            json!({"op":"patch","key":"vault/entity/absent","summary":"x",
                   "evidence":cite(&w.kept),"base_rev":1}),
            note("vault/entity/one", "Visible one", 0, &w.kept),
            note("vault/entity/cites-forgotten", "Cites", 0, &w.secret),
        ]
    });
}

/// Control: the read and planning tools hide the same records.
#[test]
fn control_read_and_plan_tools_get_equal_answers() {
    let answers = |past| {
        let w = World::new(past, true);
        let app = w.app("Reader");
        let mut out = Vec::new();
        for (tool, arguments) in [
            (
                "topic_index",
                json!({"topic":"vault","include_superseded":true,"include_summaries":true}),
            ),
            ("curated_topics", json!({})),
            ("curated_node", json!({"topic":"vault","key":HIDDEN})),
            ("curated_node", json!({"topic":"vault","key":HIDDEN_ALIAS})),
            (
                "curated_node",
                json!({"topic":"vault","key":"vault/entity/one"}),
            ),
            ("curated_edges", json!({"topic":"vault"})),
            (
                "curation_plan",
                json!({"topic":"vault","include_covered":true}),
            ),
            ("curation_plan", json!({"topic":"vault"})),
            (
                "topic_propose",
                json!({"topic_id":TOPIC,"source_ids":[w.extra]}),
            ),
            (
                "topic_propose",
                json!({"topic_id":TOPIC,"source_ids":[w.secret]}),
            ),
        ] {
            let value_sent = arguments.to_string();
            let (status, mut value) = w.call(&app, tool, arguments);
            // Equal errors would prove nothing, so pin what each call answers.
            let hidden_target = arguments_name_hidden(&value_sent, &w.secret);
            assert_eq!(
                status == 200,
                !hidden_target,
                "{tool} {value_sent}: {value}"
            );
            scrub_random(&mut value);
            out.push((tool, status, value));
        }
        out
    };
    let hidden = answers(Past::HadNotes);
    let never = answers(Past::NeverHadNotes);
    for (left, right) in hidden.iter().zip(&never) {
        assert_eq!(left, right);
    }
}

/// Requests that name a hidden record must fail; all others must succeed.
fn arguments_name_hidden(arguments: &str, secret: &str) -> bool {
    [HIDDEN, HIDDEN_ALIAS, secret]
        .iter()
        .any(|hidden| arguments.contains(hidden))
}

/// Removes ids and digests derived from per-vault randomness, at any depth.
fn scrub_random(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for key in [
                "_mp_boundary",
                "run_id",
                "plan_sha256",
                "plan_mac",
                "scope_digest",
                "archive_id",
                "snapshot_id",
            ] {
                map.remove(key);
            }
            map.values_mut().for_each(scrub_random);
        }
        Value::Array(items) => items.iter_mut().for_each(scrub_random),
        _ => {}
    }
}

#[test]
fn upsert_with_a_hidden_notes_title_answers_like_a_new_note() {
    assert_same_answer(|w| vec![note("vault/entity/new-note", HIDDEN_TITLE, 0, &w.kept)]);
}

#[test]
fn upsert_with_a_hidden_notes_alias_answers_like_a_new_note() {
    assert_same_answer(|w| {
        let mut record = note("vault/entity/new-note", "Some note", 0, &w.kept);
        record["aliases"] = json!([HIDDEN_ALIAS]);
        vec![record]
    });
}

#[test]
fn upsert_on_a_hidden_key_answers_like_a_new_key() {
    assert_same_answer(|w| vec![note(HIDDEN, "Unrelated words", 0, &w.kept)]);
}

#[test]
fn upsert_on_a_hidden_retired_key_answers_like_a_new_key() {
    assert_same_answer(|w| vec![note(HIDDEN_RETIRED, "Unrelated words", 0, &w.kept)]);
}

#[test]
fn patch_of_a_hidden_key_answers_like_an_unknown_key() {
    assert_same_answer(|w| {
        vec![json!({"op":"patch","key":HIDDEN,"summary":"x",
                    "evidence":cite(&w.kept),"base_rev":1})]
    });
}

#[test]
fn node_patch_of_a_hidden_key_answers_like_an_unknown_key() {
    let answer = |past| {
        let w = World::new(past, true);
        let app = w.app("Patcher");
        let (_, plan) = w.call(
            &app,
            "curation_plan",
            json!({"topic":"vault","include_covered":true}),
        );
        let (status, value) = w.call(
            &app,
            "node_patch",
            json!({"run_id":plan["run_id"],"shard_id":plan["shards"][0]["shard_id"],
                   "key":HIDDEN,"summary":"x","base_rev":1,"evidence":cite(&w.kept)}),
        );
        (status, plain(value))
    };
    assert_eq!(answer(Past::HadNotes), answer(Past::NeverHadNotes));
}

#[test]
fn retire_of_a_hidden_key_answers_like_an_unknown_key() {
    assert_same_answer(|w| {
        vec![json!({"op":"retire","key":HIDDEN,"evidence":cite(&w.kept),"base_rev":1})]
    });
}

#[test]
fn supersede_of_a_hidden_key_answers_like_an_unknown_key() {
    assert_same_answer(|w| {
        let mut record = note("vault/entity/newer", "Newer", 0, &w.kept);
        record["op"] = json!("supersede");
        record["supersedes"] = json!(HIDDEN);
        vec![record]
    });
}

#[test]
fn link_to_a_hidden_key_answers_like_an_unknown_key() {
    assert_same_answer(|w| {
        vec![
            json!({"op":"link","from":"vault/entity/one","rel":"related_to",
                    "to":HIDDEN,"evidence":cite(&w.kept)}),
        ]
    });
}

#[test]
fn unlink_of_a_hidden_link_answers_like_a_missing_link() {
    assert_same_answer(|w| {
        vec![
            json!({"op":"unlink","from":"vault/entity/one","rel":"depends_on",
                    "to":"vault/entity/two","evidence":cite(&w.kept)}),
        ]
    });
}

/// The same through a `topic_propose` package run.
#[test]
fn a_package_run_treats_hidden_notes_as_absent() {
    let answer = |past| {
        let w = World::new(past, true);
        let app = w.app("Proposer");
        let (status, plan) = w.call(
            &app,
            "topic_propose",
            json!({"topic_id":TOPIC,"source_ids":[w.extra]}),
        );
        assert_eq!(status, 200, "{plan}");
        let shard = &plan["shards"][0];
        let (status, value) = w.call(
            &app,
            "curation_submit",
            json!({"run_id":plan["run_id"],"shard_id":shard["shard_id"],
                   "records":[note("vault/entity/new-note", HIDDEN_TITLE, 0, &w.extra).to_string()]}),
        );
        (status, plain(value))
    };
    assert_eq!(answer(Past::HadNotes), answer(Past::NeverHadNotes));
}

/// A new note that only shares a hidden note's title is an ordinary new note.
#[test]
fn a_new_note_with_a_hidden_notes_title_is_published_as_itself() {
    assert_same_answer(|w| vec![note("vault/entity/new-note", HIDDEN_TITLE, 2, &w.kept)]);
    let w = World::new(Past::HadNotes, true);
    let (status, receipt) = w.submit(&[note("vault/entity/new-note", HIDDEN_TITLE, 0, &w.kept)]);
    assert_eq!((status, &receipt["accepted_ops"]), (200, &json!(1)));
    let published = w
        .state
        .publish_generation(receipt["generation_id"].as_str().unwrap())
        .unwrap();
    assert_eq!((published.ops_applied, published.ops_withheld), (1, 0));
    let (status, node) = w.call(
        &w.app("Reader"),
        "curated_node",
        json!({"topic":"vault","key":"vault/entity/new-note"}),
    );
    assert_eq!(status, 200, "{node}");
}

/// A new note with the key or an alias of a hidden one gets an ordinary answer
/// and is held back at publish; nothing already stored changes.
#[test]
fn a_note_with_a_hidden_key_or_alias_is_accepted_then_held_back_at_publish() {
    let records = |w: &World| {
        let mut alias = note("vault/fact/new-note", "Some note", 0, &w.kept);
        alias["kind"] = json!("fact");
        alias["aliases"] = json!([HIDDEN_ALIAS]);
        vec![note(HIDDEN, "Another title", 0, &w.kept), alias]
    };
    assert_same_answer(records);
    let w = World::new(Past::HadNotes, true);
    let before = w.state.curated_projection_digest().unwrap();
    let (status, receipt) = w.submit(&records(&w));
    assert_eq!((status, &receipt["accepted_ops"]), (200, &json!(2)));
    let published = w
        .state
        .publish_generation(receipt["generation_id"].as_str().unwrap())
        .unwrap();
    assert_eq!((published.ops_applied, published.ops_withheld), (0, 2));
    assert_eq!(w.state.curated_projection_digest().unwrap(), before);
}

/// The chat is forgotten between two submissions of one run. The staged change
/// to the now hidden note neither breaks the run nor names that note again.
#[test]
fn a_run_continues_after_a_note_it_changed_becomes_hidden() {
    let w = World::new(Past::HadNotes, false);
    let app = w.app("Writer");
    let (_, plan) = w.call(
        &app,
        "curation_plan",
        json!({"topic":"vault","source_ids":[w.kept],"include_covered":true}),
    );
    let submit = |record: Value| {
        w.call(
            &app,
            "curation_submit",
            json!({"run_id":plan["run_id"],"shard_id":plan["shards"][0]["shard_id"],
                   "records":[record.to_string()]}),
        )
    };
    let change = json!({"op":"patch","key":HIDDEN,"summary":"Third revision",
                        "evidence":cite(&w.kept),"base_rev":2});
    let (status, first) = submit(change);
    assert_eq!(
        (status, &first["accepted_ops"]),
        (200, &json!(1)),
        "{first}"
    );
    w.forget();
    let (status, second) = submit(note("vault/entity/new-note", HIDDEN_TITLE, 0, &w.kept));
    assert_eq!(
        (status, &second["accepted_ops"]),
        (200, &json!(1)),
        "{second}"
    );
    assert!(!second.to_string().contains(HIDDEN), "{second}");
    let published = w
        .state
        .publish_generation(second["generation_id"].as_str().unwrap())
        .unwrap();
    assert_eq!((published.ops_applied, published.ops_withheld), (1, 1));
}

/// Owner path: the in-process ingest function, unscoped.
#[test]
fn owner_ingest_treats_hidden_notes_as_absent() {
    let answer = |past| {
        let w = World::new(past, true);
        plain(w.ingest(
            None,
            &note("vault/entity/new-note", HIDDEN_TITLE, 0, &w.kept),
        ))
    };
    assert_eq!(answer(Past::HadNotes), answer(Past::NeverHadNotes));
}

/// Same function for a caller limited to some chats: a note citing a chat it
/// was not granted is hidden from it, although nothing was forgotten.
#[test]
fn scoped_ingest_treats_ungranted_notes_as_absent() {
    let answer = |past| {
        let w = World::new(past, false);
        let scope = Some(vec![w.kept.clone()]);
        plain(w.ingest(
            scope,
            &note("vault/entity/new-note", HIDDEN_TITLE, 0, &w.kept),
        ))
    };
    assert_eq!(answer(Past::HadNotes), answer(Past::NeverHadNotes));
}

/// The hosted tunnel cannot reach the write tools at all.
#[test]
fn the_hosted_tunnel_cannot_submit() {
    let w = World::new(Past::HadNotes, true);
    let tunnel = ClientAuthority::new(&w.state, &w.security)
        .issue_ephemeral_hosted_tunnel()
        .unwrap();
    ClientAuthority::new(&w.state, &w.security)
        .grant_read_sources(&tunnel.client.id, &[w.kept.clone()])
        .unwrap();
    let (status, plan) = w.call(
        tunnel.credential(),
        "curation_plan",
        json!({"topic":"vault","include_covered":true}),
    );
    assert_eq!(status, 200, "{plan}");
    let (status, denied) = w.call(
        tunnel.credential(),
        "curation_submit",
        json!({"run_id":plan["run_id"],"shard_id":plan["shards"][0]["shard_id"],
               "records":[note("vault/entity/new-note", HIDDEN_TITLE, 0, &w.kept).to_string()]}),
    );
    let text = denied.to_string();
    assert!(!text.contains(HIDDEN), "{text}");
    assert!(denied["accepted_ops"].is_null(), "{status} {text}");
}
