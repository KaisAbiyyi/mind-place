//! MP-R1-WP03-F2: publish and read latency of the curated store at scale.
//!
//! Synthetic, single-process measurement; NOT a native owner-device SLA.
//! The full sweep is `#[ignore]`d because staging 50k nodes with several
//! revisions takes minutes. Run it with:
//!
//! ```text
//! cargo test -p mind-place-state --test curated_perf --release -- --ignored --nocapture
//! ```
//!
//! `MP_CURATED_BENCH_NODES` (comma separated, default `1000,10000,50000`) and
//! `MP_CURATED_BENCH_REVS` (default `3`) override the sweep. A small always-on
//! smoke test keeps the harness compiling and checks the latency budget at a
//! tiny size.
use mind_place_state::{
    AssertionSource, CnfRecord, CuratedEdgeRel, CuratedNodeKind, CurationProfile, EvidenceSpan,
    NewCurationGeneration, NewTopic, SourceDescriptor, SourceKey, StateStore,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::time::Instant;

/// Agreed budget (design note, MP-R1-WP03-F2 section), release build, three
/// revisions per node, 100-op generation on top of the store:
///
/// * publish: `250 ms + 0.1 ms per node already stored` (5.25 s at 50,000
///   nodes). The remaining linear part is loading and hashing the whole
///   projection, which every published generation records as its digest;
/// * single-node, revision-history and topic edge-page reads: 50 ms at any size;
/// * one topic node page: 150 ms at 50,000 nodes.
fn publish_budget_ms(nodes: usize) -> u128 {
    250 + nodes as u128 / 10
}
const READ_BUDGET_MS: u128 = 50;
const TOPIC_PAGE_BUDGET_MS: u128 = 150;

fn span(src: &str, tag: &str) -> EvidenceSpan {
    let digest = format!("{:x}", Sha256::digest(tag.as_bytes()));
    EvidenceSpan {
        src: src.to_owned(),
        msg: 0,
        span: [0, 5],
        sha: format!("b3:{digest}"),
        quote: None,
    }
}

fn setup() -> (tempfile::TempDir, StateStore, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let db = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
    let src = db
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "bench",
            source_kind: "conversation",
            key: SourceKey::External("bench-1"),
        })
        .unwrap();
    let topic = db
        .create_topic(&NewTopic {
            id: "topic:bench",
            slug: "bench",
            name: "Bench",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();
    (dir, db, topic.id, src)
}

fn stage(db: &StateStore, topic_id: &str, id: &str, records: &[CnfRecord]) {
    db.create_staged_generation(&NewCurationGeneration {
        id,
        topic_id,
        run_id: id,
        profile: CurationProfile::Detailed,
        asserted_by: AssertionSource::User,
        model_id: None,
        base_generation_id: None,
    })
    .unwrap();
    for (index, chunk) in records.chunks(200).enumerate() {
        // 10 chunks of 200 per shard (<= 2,000 records per shard).
        let shard = format!("shard-{:02}", index / 10);
        db.append_staged_ops(id, &shard, chunk).unwrap();
    }
}

fn upsert(src: &str, n: usize) -> CnfRecord {
    CnfRecord::Upsert {
        key: format!("bench/fact/n{n}"),
        kind: CuratedNodeKind::Fact,
        title: format!("Node {n}"),
        summary: format!("Summary of node {n}"),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![format!("alias {n}")],
        evidence: vec![span(src, &format!("u{n}"))],
        confidence: None,
        base_rev: 0,
    }
}

fn patch(src: &str, n: usize, base_rev: i64) -> CnfRecord {
    CnfRecord::Patch {
        key: format!("bench/fact/n{n}"),
        title: None,
        summary: Some(format!("Summary of node {n} at rev {}", base_rev + 1)),
        body: None,
        clear_body: false,
        attrs: None,
        aliases: None,
        evidence: vec![span(src, &format!("p{n}:{base_rev}"))],
        confidence: None,
        base_rev,
    }
}

fn link(src: &str, a: usize, b: usize) -> CnfRecord {
    CnfRecord::Link {
        from: format!("bench/fact/n{a}"),
        rel: CuratedEdgeRel::RelatedTo,
        to: format!("bench/fact/n{b}"),
        evidence: vec![span(src, &format!("l{a}:{b}"))],
        confidence: None,
    }
}

struct Timings {
    nodes: usize,
    revs: usize,
    publish_small_ms: u128,
    get_node_ms: u128,
    list_page_ms: u128,
    revisions_ms: u128,
    edges_page_ms: u128,
    verify_ms: u128,
    rebuild_ms: u128,
}

fn run(nodes: usize, revs: usize) -> Timings {
    let (_dir, db, topic_id, src) = setup();
    for r in 0..revs {
        let records: Vec<CnfRecord> = if r == 0 {
            (0..nodes).map(|n| upsert(&src, n)).collect()
        } else {
            (0..nodes).map(|n| patch(&src, n, r as i64)).collect()
        };
        let gen_id = format!("gen:bulk-{r}");
        stage(&db, &topic_id, &gen_id, &records);
        db.publish_generation(&gen_id).unwrap();
    }
    // A handful of edges so edge reads have something to return.
    let edges: Vec<CnfRecord> = (0..nodes.min(100))
        .map(|n| link(&src, n, (n + 1) % nodes))
        .collect();
    stage(&db, &topic_id, "gen:edges", &edges);
    db.publish_generation("gen:edges").unwrap();

    // Small generation: 100 patches on the latest revision.
    let small: Vec<CnfRecord> = (0..nodes.min(100))
        .map(|n| patch(&src, n, revs as i64))
        .collect();
    stage(&db, &topic_id, "gen:small", &small);
    let begin = Instant::now();
    db.publish_generation("gen:small").unwrap();
    let publish_small_ms = begin.elapsed().as_millis();

    let key = format!("bench/fact/n{}", nodes / 2);
    let begin = Instant::now();
    assert!(db.get_curated_node(&key).unwrap().is_some());
    let get_node_ms = begin.elapsed().as_millis();

    let begin = Instant::now();
    assert_eq!(
        db.list_topic_curated_nodes(&topic_id, true, 50)
            .unwrap()
            .len(),
        50.min(nodes)
    );
    let list_page_ms = begin.elapsed().as_millis();

    let begin = Instant::now();
    assert!(!db.curated_node_revisions(&key).unwrap().is_empty());
    let revisions_ms = begin.elapsed().as_millis();

    let begin = Instant::now();
    assert!(!db
        .list_topic_curated_edges(&topic_id, false, 50)
        .unwrap()
        .is_empty());
    let edges_page_ms = begin.elapsed().as_millis();

    let begin = Instant::now();
    db.verify_curated_integrity().unwrap();
    let verify_ms = begin.elapsed().as_millis();

    let begin = Instant::now();
    db.rebuild_curated_store().unwrap();
    let rebuild_ms = begin.elapsed().as_millis();

    Timings {
        nodes,
        revs,
        publish_small_ms,
        get_node_ms,
        list_page_ms,
        revisions_ms,
        edges_page_ms,
        verify_ms,
        rebuild_ms,
    }
}

fn report(t: &Timings) {
    eprintln!(
        "curated-bench nodes={} revs={} publish_small_ms={} get_node_ms={} list_page_ms={} \
         revisions_ms={} edges_page_ms={} verify_ms={} rebuild_ms={}",
        t.nodes,
        t.revs,
        t.publish_small_ms,
        t.get_node_ms,
        t.list_page_ms,
        t.revisions_ms,
        t.edges_page_ms,
        t.verify_ms,
        t.rebuild_ms
    );
}

#[test]
#[ignore = "minutes-long scale sweep; run explicitly with --release --ignored --nocapture"]
fn curated_store_publish_and_read_latency_sweep() {
    let sizes: Vec<usize> = std::env::var("MP_CURATED_BENCH_NODES")
        .unwrap_or_else(|_| "1000,10000,50000".to_owned())
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let revs: usize = std::env::var("MP_CURATED_BENCH_REVS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3);
    for nodes in sizes {
        let t = run(nodes, revs);
        report(&t);
        if !cfg!(debug_assertions) {
            assert!(
                t.publish_small_ms <= publish_budget_ms(nodes),
                "publish {} ms over budget at {nodes} nodes",
                t.publish_small_ms
            );
            assert!(t.get_node_ms <= READ_BUDGET_MS);
            assert!(t.revisions_ms <= READ_BUDGET_MS);
            assert!(t.edges_page_ms <= READ_BUDGET_MS);
            assert!(t.list_page_ms <= TOPIC_PAGE_BUDGET_MS);
        }
    }
}

#[test]
fn curated_store_latency_smoke_stays_within_budget() {
    let t = run(300, 2);
    report(&t);
    // Debug builds are slow, so the smoke test only guards against pathological
    // growth; the release budget is asserted by the ignored sweep above.
    let allowance = publish_budget_ms(300) * 20;
    assert!(
        t.publish_small_ms < allowance,
        "publish took {} ms",
        t.publish_small_ms
    );
    assert!(t.get_node_ms < allowance);
}
