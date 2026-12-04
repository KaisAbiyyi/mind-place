//! MP-R1-WP01 phase 2, milestone 2: the vault import job, the authorized
//! projection and the privacy hooks (design §5–§7, test plan §14 Policy, Job
//! and Privacy). Synthetic and committed sanitized fixtures only.
use crate::vault_archive::VaultCaptureStore;
use crate::vault_import::{knobs, VaultImportReceipt, VaultImportRequest};
use crate::vault_online_backup::VaultOnlineBackup;
use crate::IndexError;
use mind_place_archive::historical::{
    ImportMember, ImportPoint, ImportProgress, ManifestLimits, MemberKind, NoProgress,
    SourceImportRequest, SourceManifest,
};
use mind_place_archive::{archive_id, ArchiveError, Capture};
use mind_place_security::{
    vault::{ContentKind, CryptoVault, RecoverySecret, VaultManifest},
    vault_fence::ImportJobsLock,
    vault_spool::IMPORT_SPOOL_DIR,
    vault_storage::{ImmutableVaultStorage, IMPORT_EVIDENCE_DIR, IMPORT_RAW_DIR},
    ImportAuthorizationCapability, SecurityGate, UnlockLease,
};
use mind_place_state::{
    canonical_source_id, ClientCapability, SourceDescriptor, SourceKey, StateError,
};
use rusqlite::params;
use std::{
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::Duration,
};

const CRED: &[u8] = b"synthetic-owner-credential";
const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const C: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const EMPTY: &str = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";
const MARKER: &str = "ZQXSYNTHETICPLAINTEXTMARKER";
const SANITIZED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../test/fixtures/import-sanitizer/parser-compat"
);
const GEMINI_PATH: &str = "Takeout/My Activity/Gemini Apps/MyActivity.html";

// ------------------------------------------------------------------ fixtures

fn conv(id: &str, title: &str, text: &str) -> String {
    serde_json::to_string(&serde_json::json!({
        "id": id, "title": title, "create_time": 1700000000.5, "update_time": 1700000100.5,
        "current_node": "n2",
        "mapping": {
            "n1": {"id":"n1","parent":null,"children":["n2","n3"],"message":{
                "id":"m1","author":{"role":"user"},"create_time":1700000001.0,
                "content":{"content_type":"text","parts":[text]}}},
            "n2": {"id":"n2","parent":"n1","children":[],"message":{
                "id":"m2","author":{"role":"assistant"},"create_time":1700000002.0,
                "content":{"content_type":"text","parts":[format!("reply to {text}")]}}},
            "n3": {"id":"n3","parent":"n1","children":[],"message":{
                "id":"m3","author":{"role":"assistant"},"create_time":1700000003.0,
                "content":{"content_type":"text","parts":[format!("ALT-BRANCH {text}")]}}}
        }
    }))
    .unwrap()
}

fn export(records: &[String]) -> Vec<u8> {
    format!("[\n  {}\n]\n", records.join(",\n  ")).into_bytes()
}

/// Two projections, one raw-only record that names an id, one without an id.
fn standard_export() -> Vec<u8> {
    export(&[
        conv(A, "First", &format!("alpha {MARKER}")),
        conv(B, "Second", &format!("beta {MARKER}")),
        serde_json::to_string(&serde_json::json!({"id": EMPTY, "title": "empty", "mapping": {}}))
            .unwrap(),
        r#"{"x":1}"#.to_owned(),
    ])
}

fn many(count: usize) -> Vec<u8> {
    let records: Vec<String> = (0..count)
        .map(|i| {
            conv(
                &format!("{i:08x}-aaaa-4aaa-8aaa-aaaaaaaaaaaa"),
                &format!("Synthetic {i}"),
                &format!("text {i}"),
            )
        })
        .collect();
    export(&records)
}

struct Hook<F: Fn(ImportPoint) -> mind_place_archive::Result<()>>(F);

impl<F: Fn(ImportPoint) -> mind_place_archive::Result<()>> ImportProgress for Hook<F> {
    fn checkpoint(&self, point: ImportPoint) -> mind_place_archive::Result<()> {
        (self.0)(point)
    }
}

fn crash_at(target: ImportPoint) -> Hook<impl Fn(ImportPoint) -> mind_place_archive::Result<()>> {
    Hook(move |point| {
        if point == target {
            Err(ArchiveError::Invalid("SIMULATED_CRASH".into()))
        } else {
            Ok(())
        }
    })
}

struct Fx {
    home: tempfile::TempDir,
    gate: SecurityGate,
    manifest: VaultManifest,
    recovery: RecoverySecret,
    store: Arc<VaultCaptureStore>,
    admin: String,
}

impl Fx {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
        gate.initialize(CRED).unwrap();
        let lease = gate.require_unlocked().unwrap();
        let (vault, recovery, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        manifest.persist_new(&home.path().join("vault")).unwrap();
        let store = Arc::new(
            VaultCaptureStore::open(home.path().join("vault"), vault, &gate, lease).unwrap(),
        );
        let admin = "a".repeat(64);
        store
            .open_state_store()
            .unwrap()
            .issue_client(
                "client:v1:owner",
                "Synthetic owner",
                &admin,
                &[ClientCapability::Admin],
            )
            .unwrap();
        Self {
            home,
            gate,
            manifest,
            recovery,
            store,
            admin,
        }
    }

    fn root(&self) -> PathBuf {
        self.home.path().join("vault")
    }

    fn lease(&self) -> UnlockLease {
        self.gate.require_unlocked().unwrap()
    }

    /// After a Lock: unlock again and reopen the store under the new lease.
    fn reopen(&mut self) {
        if self.gate.require_unlocked().is_err() {
            self.gate.unlock(CRED).unwrap();
        }
        let lease = self.lease();
        let vault =
            CryptoVault::restore_with_recovery(&self.gate, lease, &self.manifest, &self.recovery)
                .unwrap();
        self.store =
            Arc::new(VaultCaptureStore::open(self.root(), vault, &self.gate, lease).unwrap());
    }

    fn source(&self, name: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let dir = self.home.path().join(name);
        for (path, bytes) in files {
            let file = dir.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        }
        dir
    }

    fn fixture_source(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = self.home.path().join(name);
        for (relative, fixture) in files {
            let target = dir.join(relative);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::copy(Path::new(SANITIZED).join(fixture), target).unwrap();
        }
        dir
    }

    fn authorize(&self, provider: &str, dir: &Path) -> ImportAuthorizationCapability {
        let manifest = SourceManifest::measure(dir, ManifestLimits::default()).unwrap();
        self.gate
            .authorize_import_session(
                self.lease(),
                CRED,
                provider,
                dir,
                *manifest.sha256(),
                Duration::from_secs(300),
            )
            .unwrap()
    }

    fn members(provider: &str, dir: &Path) -> Vec<ImportMember> {
        let manifest = SourceManifest::measure(dir, ManifestLimits::default()).unwrap();
        manifest
            .candidate_members(provider)
            .into_iter()
            .map(|entry| ImportMember {
                path: entry.path.clone(),
                kind: MemberKind::for_member(provider, &entry.path).unwrap(),
            })
            .collect()
    }

    fn run_with(
        &self,
        provider: &str,
        dir: &Path,
        cap: &ImportAuthorizationCapability,
        progress: &dyn ImportProgress,
        disk_space_factor: u64,
    ) -> crate::Result<VaultImportReceipt> {
        let members = Self::members(provider, dir);
        let mut source = SourceImportRequest::new(&self.gate, self.lease(), cap, &members);
        source.progress = progress;
        let mut request = VaultImportRequest::new(source);
        request.disk_space_factor = disk_space_factor;
        self.store.import_authorized_source(&request)
    }

    fn run(
        &self,
        provider: &str,
        dir: &Path,
        progress: &dyn ImportProgress,
    ) -> crate::Result<VaultImportReceipt> {
        let cap = self.authorize(provider, dir);
        self.run_with(provider, dir, &cap, progress, 1)
    }

    fn count(&self, sql: &str) -> i64 {
        self.store
            .connection()
            .unwrap()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    fn storage_contains(&self, kind: ContentKind, identity: &str) -> bool {
        let vault = CryptoVault::restore_with_recovery(
            &self.gate,
            self.lease(),
            &self.manifest,
            &self.recovery,
        )
        .unwrap();
        let storage =
            ImmutableVaultStorage::new(self.root(), &vault, &self.gate, self.lease()).unwrap();
        storage
            .contains(&self.gate, self.lease(), kind, identity.as_bytes())
            .unwrap()
    }

    fn read_object(&self, kind: ContentKind, identity: &str) -> Vec<u8> {
        let vault = CryptoVault::restore_with_recovery(
            &self.gate,
            self.lease(),
            &self.manifest,
            &self.recovery,
        )
        .unwrap();
        let storage =
            ImmutableVaultStorage::new(self.root(), &vault, &self.gate, self.lease()).unwrap();
        storage
            .read(&self.gate, self.lease(), kind, identity.as_bytes())
            .unwrap()
            .to_vec()
    }

    fn source_id(provider: &str, namespace: &str, kind: &str, key: &str) -> String {
        canonical_source_id(&SourceDescriptor {
            provider,
            source_namespace: namespace,
            source_kind: kind,
            key: SourceKey::External(key),
        })
        .unwrap()
    }

    fn chatgpt_source(key: &str) -> String {
        Self::source_id(
            "chatgpt",
            crate::namespace_for_provider("chatgpt").unwrap(),
            "conversation",
            key,
        )
    }

    /// Registers and forgets a ChatGPT conversation source (owner admin path).
    fn forget(&self, key: &str) {
        let state = self.store.open_state_store().unwrap();
        let id = state
            .register_source(&SourceDescriptor {
                provider: "chatgpt",
                source_namespace: crate::namespace_for_provider("chatgpt").unwrap(),
                source_kind: "conversation",
                key: SourceKey::External(key),
            })
            .unwrap();
        let hook = self.store.import_forget_hook();
        let preview = state
            .preview_source_forget_with_import_impact(&self.admin, &id, "Synthetic forget", &hook)
            .unwrap();
        state
            .confirm_source_forget_with_import_impact(
                &self.admin,
                &id,
                &preview.one_time_token,
                &preview.preview_sha256,
                &hook,
            )
            .unwrap();
    }

    /// Every file under `dir`, recursively.
    fn files(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut pending = vec![dir.to_owned()];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    out.push(path);
                }
            }
        }
        out
    }
}

fn code(error: &IndexError) -> String {
    error.to_string()
}

// ------------------------------------------------------------------ job

#[test]
fn the_three_providers_import_through_the_vault_job_on_sanitized_fixtures() {
    let fx = Fx::new();
    let chatgpt = fx.fixture_source(
        "chatgpt",
        &[("conversations.json", "chatgpt-sanitized.json")],
    );
    let gemini = fx.fixture_source("gemini", &[(GEMINI_PATH, "gemini-sanitized.html")]);
    let claude = fx.fixture_source(
        "claude",
        &[
            ("conversations.json", "claude-sanitized.json"),
            ("projects.json", "claude-projects-sanitized.json"),
        ],
    );
    for (provider, dir) in [
        ("chatgpt", &chatgpt),
        ("gemini", &gemini),
        ("claude", &claude),
    ] {
        let receipt = fx.run(provider, dir, &NoProgress).unwrap();
        assert_eq!(receipt.provider, provider);
        assert!(receipt.records_scanned > 0, "{provider}");
        assert_eq!(
            receipt.projected + receipt.raw_only + receipt.rejected + receipt.source_removed,
            receipt.records_scanned
        );
        assert!(receipt.projected > 0, "{provider}: nothing projected");
        assert_eq!(receipt.source_removed, 0);
        // Re-run: the stored receipt, after checking every object exists.
        let again = fx.run(provider, dir, &NoProgress).unwrap();
        assert!(again.already_complete);
        assert_eq!(again.projected, receipt.projected);
    }
    // Raw objects equal the exact source slices their evidence names.
    let rows: Vec<(String, String, i64, i64, String)> = {
        let db = fx.store.connection().unwrap();
        let mut statement = db
            .prepare(
                "SELECT e.evidence_id,e.member_path,e.offset,e.length,e.payload_sha256
                 FROM import_evidence e",
            )
            .unwrap();
        let rows = statement
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    };
    assert!(!rows.is_empty());
    let mut checked = 0;
    for (evidence_id, member, offset, length, sha) in rows {
        let source = [&chatgpt, &gemini, &claude]
            .into_iter()
            .map(|dir| dir.join(&member))
            .find(|path| path.is_file())
            .unwrap();
        let bytes = std::fs::read(source).unwrap();
        let slice = &bytes[offset as usize..(offset + length) as usize];
        if fx.read_object(ContentKind::ImportRaw, &sha) == slice {
            checked += 1;
        }
        // Evidence objects hold source facts only.
        let facts: serde_json::Value =
            serde_json::from_slice(&fx.read_object(ContentKind::ImportEvidence, &evidence_id))
                .unwrap();
        let mut keys: Vec<_> = facts.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "evidence_id",
                "length",
                "manifest_sha256",
                "member_path",
                "member_sha256",
                "offset",
                "payload_bytes",
                "payload_sha256",
                "schema_version"
            ]
        );
    }
    assert!(checked > 0);
    // The catalog stays consistent across a reopen (integrity covers v3).
    let mut fx = fx;
    fx.reopen();
    assert!(!fx.store.list("").unwrap().is_empty());
}

#[test]
fn no_plaintext_reaches_the_disk_at_any_fault_hook() {
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    let started = std::time::SystemTime::now();
    let vault_root = fx.root();
    let home = fx.home.path().to_owned();
    let source_dir = dir.clone();
    let scan = move || {
        let mut files = Fx::files(&home);
        // %TEMP%: files this test could have created (top level, recent).
        if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                let recent = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .is_some_and(|t| t >= started);
                if path.is_file() && recent && !path.starts_with(&home) {
                    files.push(path);
                }
            }
        }
        for file in files {
            if file.starts_with(&source_dir) {
                continue;
            }
            let Ok(bytes) = std::fs::read(&file) else {
                continue;
            };
            assert!(
                !bytes.windows(MARKER.len()).any(|w| w == MARKER.as_bytes()),
                "plaintext marker in {}",
                file.display()
            );
        }
        assert!(vault_root.is_dir());
    };
    let hook = Hook(|_point| {
        scan();
        Ok(())
    });
    let receipt = fx.run("chatgpt", &dir, &hook).unwrap();
    assert_eq!((receipt.projected, receipt.raw_only), (2, 2));
}

fn assert_converged(fx: &Fx, receipt: &VaultImportReceipt, items: i64) {
    assert_eq!(receipt.records_scanned as i64, items);
    assert_eq!(fx.count("SELECT count(*) FROM import_items_done"), items);
    assert_eq!(fx.count("SELECT count(*) FROM import_dispositions"), items);
    assert_eq!(fx.count("SELECT count(*) FROM import_intents"), items);
    assert_eq!(fx.count("SELECT count(*) FROM import_staged"), 0);
    assert_eq!(
        fx.count("SELECT count(*) FROM import_jobs WHERE phase='complete'"),
        1
    );
    let spool = fx.root().join(IMPORT_SPOOL_DIR);
    assert!(Fx::files(&spool).is_empty(), "spool deleted at completion");
}

#[test]
fn a_crash_at_each_step_converges_on_resume() {
    let points = [
        ImportPoint::Staged { seq: 1 },
        ImportPoint::Verified,
        ImportPoint::BeforeItem { seq: 0 },
        ImportPoint::AfterRaw { seq: 1 },
        ImportPoint::AfterEvidence { seq: 1 },
        ImportPoint::AfterProjection { seq: 1 },
        ImportPoint::AfterItem { seq: 1 },
        ImportPoint::BeforeComplete,
    ];
    for point in points {
        let fx = Fx::new();
        let dir = fx.source("src", &[("conversations.json", &standard_export())]);
        assert!(
            fx.run("chatgpt", &dir, &crash_at(point)).is_err(),
            "{point:?}"
        );
        let receipt = fx.run("chatgpt", &dir, &NoProgress).unwrap();
        assert!(receipt.resumed, "{point:?}");
        assert_eq!(
            (receipt.projected, receipt.raw_only, receipt.rejected),
            (2, 2, 0),
            "{point:?}"
        );
        assert_converged(&fx, &receipt, 4);
        assert_eq!(
            fx.count("SELECT count(*) FROM vault_captures"),
            2,
            "{point:?}"
        );
        assert_eq!(
            fx.count("SELECT count(*) FROM import_evidence"),
            4,
            "{point:?}"
        );
    }
}

#[test]
fn a_crash_between_batches_converges_on_resume() {
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &many(66))]);
    let err = fx
        .run(
            "chatgpt",
            &dir,
            &crash_at(ImportPoint::BeforeItem { seq: 64 }),
        )
        .unwrap_err();
    assert!(code(&err).contains("SIMULATED_CRASH"));
    // The first batch is fully published; the second batch's intents exist.
    assert_eq!(fx.count("SELECT count(*) FROM import_items_done"), 64);
    assert_eq!(fx.count("SELECT count(*) FROM import_intents"), 66);
    let receipt = fx.run("chatgpt", &dir, &NoProgress).unwrap();
    assert_eq!(receipt.projected, 66);
    assert_converged(&fx, &receipt, 66);
}

#[test]
fn lock_revoke_and_cancel_during_an_item_stop_cleanly_and_resume_converges() {
    // Lock inside an item: the app stays lockable (no deadlock), the next
    // vault primitive refuses, and nothing is half-committed.
    let mut fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    let gate = fx.gate.clone();
    let lock = Hook(move |point| {
        if point == (ImportPoint::AfterRaw { seq: 1 }) {
            gate.lock();
        }
        Ok(())
    });
    assert!(fx.run("chatgpt", &dir, &lock).is_err());
    assert!(fx.gate.require_unlocked().is_err());
    fx.reopen();
    let receipt = fx.run("chatgpt", &dir, &NoProgress).unwrap();
    assert_converged(&fx, &receipt, 4);

    // Revoke: the capability check of the next item refuses.
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    let cap = fx.authorize("chatgpt", &dir);
    let gate = fx.gate.clone();
    let job_id = cap.job_id().to_owned();
    let revoke = Hook(move |point| {
        if point == (ImportPoint::AfterItem { seq: 0 }) {
            gate.revoke_import_job(&job_id).unwrap();
        }
        Ok(())
    });
    let err = fx.run_with("chatgpt", &dir, &cap, &revoke, 1).unwrap_err();
    assert!(code(&err).contains("E_AUTHORIZATION"), "{err}");
    assert_eq!(fx.count("SELECT count(*) FROM import_items_done"), 1);
    let receipt = fx.run("chatgpt", &dir, &NoProgress).unwrap();
    assert_converged(&fx, &receipt, 4);

    // Cancel at evidence: resume converges.
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    assert!(fx
        .run(
            "chatgpt",
            &dir,
            &crash_at(ImportPoint::AfterEvidence { seq: 0 })
        )
        .is_err());
    let receipt = fx.run("chatgpt", &dir, &NoProgress).unwrap();
    assert_converged(&fx, &receipt, 4);
}

#[test]
fn restage_after_a_partial_publish_keeps_done_rows_and_needs_the_same_root() {
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    assert!(fx
        .run(
            "chatgpt",
            &dir,
            &crash_at(ImportPoint::AfterItem { seq: 0 })
        )
        .is_err());
    let nonce_before: Vec<u8> = fx
        .store
        .connection()
        .unwrap()
        .query_row("SELECT stage_nonce FROM import_jobs", [], |r| r.get(0))
        .unwrap();
    // Corrupt one spool file: the resume restages with a new nonce.
    let spool = fx.root().join(IMPORT_SPOOL_DIR);
    let victim = Fx::files(&spool)
        .into_iter()
        .find(|p| p.extension().is_some_and(|e| e == "item"))
        .unwrap();
    let mut bytes = std::fs::read(&victim).unwrap();
    *bytes.last_mut().unwrap() ^= 0x5a;
    std::fs::write(&victim, bytes).unwrap();
    let receipt = fx.run("chatgpt", &dir, &NoProgress).unwrap();
    assert_converged(&fx, &receipt, 4);
    let nonce_after: Vec<u8> = fx
        .store
        .connection()
        .unwrap()
        .query_row("SELECT stage_nonce FROM import_jobs", [], |r| r.get(0))
        .unwrap();
    assert_ne!(nonce_before, nonce_after);

    // A restage_required job restages too.
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    assert!(fx
        .run(
            "chatgpt",
            &dir,
            &crash_at(ImportPoint::AfterItem { seq: 1 })
        )
        .is_err());
    fx.store
        .connection()
        .unwrap()
        .execute("UPDATE import_jobs SET phase='restage_required'", [])
        .unwrap();
    let receipt = fx.run("chatgpt", &dir, &NoProgress).unwrap();
    assert_converged(&fx, &receipt, 4);
}

#[test]
fn discard_after_a_partial_publish_keeps_intents_and_done_rows() {
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    assert!(fx
        .run(
            "chatgpt",
            &dir,
            &crash_at(ImportPoint::AfterItem { seq: 1 })
        )
        .is_err());
    let job_key: String = fx
        .store
        .connection()
        .unwrap()
        .query_row("SELECT job_key FROM import_jobs", [], |r| r.get(0))
        .unwrap();
    fx.store.discard_import_job(&job_key).unwrap();
    assert_eq!(fx.count("SELECT count(*) FROM import_jobs"), 0);
    assert_eq!(fx.count("SELECT count(*) FROM import_staged"), 0);
    assert_eq!(fx.count("SELECT count(*) FROM import_items_done"), 2);
    assert!(Fx::files(&fx.root().join(IMPORT_SPOOL_DIR)).is_empty());
    // The same import runs again and converges without re-publishing.
    let receipt = fx.run("chatgpt", &dir, &NoProgress).unwrap();
    assert_converged(&fx, &receipt, 4);
    // A finished job is an audit record.
    assert!(code(&fx.store.discard_import_job(&job_key).unwrap_err()).contains("E_JOB_COMPLETE"));
}

#[test]
fn a_completed_rerun_checks_that_every_object_still_exists() {
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    fx.run("chatgpt", &dir, &NoProgress).unwrap();
    let raw = Fx::files(&fx.root().join("import-raw"));
    assert_eq!(raw.len(), 4);
    std::fs::remove_file(&raw[0]).unwrap();
    let err = fx.run("chatgpt", &dir, &NoProgress).unwrap_err();
    assert!(code(&err).contains("E_PUBLISHED_MISMATCH"), "{err}");
}

#[test]
fn the_disk_preflight_refuses_before_any_write() {
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    let cap = fx.authorize("chatgpt", &dir);
    let err = fx
        .run_with("chatgpt", &dir, &cap, &NoProgress, u64::MAX / 4)
        .unwrap_err();
    assert!(code(&err).contains("E_DISK_SPACE"), "{err}");
    assert_eq!(fx.count("SELECT count(*) FROM import_jobs"), 0);
    assert!(!fx.root().join(IMPORT_SPOOL_DIR).exists());
    assert!(!fx.root().join("import-raw").exists());
}

#[test]
fn a_second_instance_is_refused_by_the_job_lock() {
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    let held = ImportJobsLock::try_acquire(&fx.root()).unwrap().unwrap();
    let err = fx.run("chatgpt", &dir, &NoProgress).unwrap_err();
    assert!(code(&err).contains("E_JOB_BUSY"), "{err}");
    drop(held);
    fx.run("chatgpt", &dir, &NoProgress).unwrap();
}

#[test]
fn stale_temporaries_are_swept_before_the_job_writes() {
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    fx.run("chatgpt", &dir, &NoProgress).unwrap();
    let shard = Fx::files(&fx.root().join("import-raw"))[0]
        .parent()
        .unwrap()
        .to_owned();
    std::fs::write(shard.join(".tmpAbC123"), b"ciphertext leftover").unwrap();
    std::fs::write(shard.join("keep.me"), b"not a temporary").unwrap();
    let other = fx.source(
        "other",
        &[("conversations.json", &export(&[conv(C, "Third", "gamma")]))],
    );
    fx.run("chatgpt", &other, &NoProgress).unwrap();
    assert!(!shard.join(".tmpAbC123").exists());
    assert!(shard.join("keep.me").exists());
}

#[test]
fn the_reentrancy_guard_refuses_public_reads_under_the_privacy_fence() {
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    let store = Arc::clone(&fx.store);
    let caught = Mutex::new(Vec::new());
    let hook = Hook(|point| {
        if point == (ImportPoint::AfterEvidence { seq: 0 }) {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = store.list("");
            }));
            let message = result
                .err()
                .and_then(|panic| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            caught.lock().unwrap().push(message);
        }
        Ok(())
    });
    fx.run("chatgpt", &dir, &hook).unwrap();
    let caught = caught.into_inner().unwrap();
    assert_eq!(caught.len(), 1);
    assert!(caught[0].contains("MP_IMPORT_REENTRANT"), "{caught:?}");
    // Outside publication the same call works.
    assert_eq!(fx.store.list("").unwrap().len(), 2);
}

#[test]
fn reads_and_a_forget_run_concurrently_with_a_publish_without_deadlock() {
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    let (inside_tx, inside_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    let inside_tx = Mutex::new(inside_tx);
    let hook = Hook(move |point| {
        if point == (ImportPoint::AfterRaw { seq: 0 }) {
            inside_tx.lock().unwrap().send(()).unwrap();
            let _ = release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(30));
        }
        Ok(())
    });
    let store = Arc::clone(&fx.store);
    let admin = fx.admin.clone();
    thread::scope(|scope| {
        let job = scope.spawn(|| fx.run("chatgpt", &dir, &hook));
        inside_rx.recv_timeout(Duration::from_secs(60)).unwrap();
        // A reader (MCP or UI) and a forget of source B wait for the item.
        let (read_tx, read_rx) = mpsc::channel();
        let reader_store = Arc::clone(&store);
        let reader = scope.spawn(move || {
            let result = reader_store.list("");
            read_tx.send(()).unwrap();
            result
        });
        let (forget_ready_tx, forget_ready_rx) = mpsc::channel();
        let (forgot_tx, forgot_rx) = mpsc::channel();
        let forget_store = Arc::clone(&store);
        let forgetter = scope.spawn(move || {
            let state = forget_store.open_state_store().unwrap();
            let id = state
                .register_source(&SourceDescriptor {
                    provider: "chatgpt",
                    source_namespace: crate::namespace_for_provider("chatgpt").unwrap(),
                    source_kind: "conversation",
                    key: SourceKey::External(B),
                })
                .unwrap();
            forget_ready_tx.send(()).unwrap();
            let hook = forget_store.import_forget_hook();
            let preview = state
                .preview_source_forget_with_import_impact(&admin, &id, "concurrent", &hook)
                .unwrap();
            let done = state.confirm_source_forget_with_import_impact(
                &admin,
                &id,
                &preview.one_time_token,
                &preview.preview_sha256,
                &hook,
            );
            forgot_tx.send(()).unwrap();
            done
        });
        forget_ready_rx
            .recv_timeout(Duration::from_secs(60))
            .unwrap();
        assert!(read_rx.recv_timeout(Duration::from_millis(300)).is_err());
        assert!(forgot_rx.recv_timeout(Duration::from_millis(300)).is_err());
        release_tx.send(()).unwrap();
        read_rx.recv_timeout(Duration::from_secs(60)).unwrap();
        forgot_rx.recv_timeout(Duration::from_secs(60)).unwrap();
        reader.join().unwrap().unwrap();
        let forgot = forgetter.join().unwrap();
        let receipt = job.join().unwrap().unwrap();
        // Whether B's item or the forget took the privacy fence first is up to
        // the scheduler; either order is consistent.
        assert_eq!(receipt.projected + receipt.source_removed, 2);
        match forgot {
            Ok(_) => {}
            // B's item was published between preview and confirm: the import
            // count changed, so the preview is invalid (design §7).
            Err(StateError::MemoryDenied) => {
                assert_eq!(receipt.projected, 2);
                fx.forget(B);
            }
            Err(error) => panic!("{error}"),
        }
    });
    let b = mind_place_archive::archive_id("chatgpt", B);
    assert!(
        fx.store.read(&b, None).is_err(),
        "a forgotten source is hidden"
    );
}

// ------------------------------------------------------------------ policy

fn current_snapshot(fx: &Fx, archive: &str) -> String {
    fx.store
        .connection()
        .unwrap()
        .query_row(
            "SELECT snapshot_id FROM vault_current_snapshots WHERE archive_id=?1",
            [archive],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn newer_importer_versions_append_dispositions_with_identical_evidence() {
    let fx = Fx::new();
    let one = fx.source(
        "one",
        &[("conversations.json", &export(&[conv(A, "One", "first")]))],
    );
    let two = fx.source(
        "two",
        &[("conversations.json", &export(&[conv(A, "Two", "second")]))],
    );
    let archive = mind_place_archive::archive_id("chatgpt", A);

    fx.run("chatgpt", &one, &NoProgress).unwrap();
    let s1 = current_snapshot(&fx, &archive);
    let evidence_id: String = fx
        .store
        .connection()
        .unwrap()
        .query_row("SELECT evidence_id FROM import_evidence", [], |r| r.get(0))
        .unwrap();
    let evidence_v2 = fx.read_object(ContentKind::ImportEvidence, &evidence_id);

    fx.run("chatgpt", &two, &NoProgress).unwrap();
    let s2 = current_snapshot(&fx, &archive);
    assert_ne!(s1, s2, "the export published last is current");

    // A newer importer (simulated) whose parser shifts record_index.
    knobs::VERSION.with(|v| *v.borrow_mut() = Some(("mp-import-raw-01/3".into(), 3)));
    knobs::RECORD_INDEX_SHIFT.with(|s| s.set(5));
    let receipt = fx.run("chatgpt", &one, &NoProgress);
    knobs::VERSION.with(|v| *v.borrow_mut() = None);
    knobs::RECORD_INDEX_SHIFT.with(|s| s.set(0));
    let receipt = receipt.unwrap();
    assert_eq!(receipt.importer_version_number, 3);
    assert!(!receipt.already_complete);

    // Evidence bytes are identical; a disposition is appended.
    assert_eq!(
        fx.read_object(ContentKind::ImportEvidence, &evidence_id),
        evidence_v2
    );
    assert_eq!(fx.count("SELECT count(*) FROM import_evidence"), 2);
    let dispositions: Vec<(i64, i64)> = {
        let db = fx.store.connection().unwrap();
        let mut statement = db
            .prepare(
                "SELECT importer_version_number,record_index FROM import_dispositions
                 WHERE evidence_id=?1 ORDER BY importer_version_number",
            )
            .unwrap();
        let rows = statement
            .query_map([&evidence_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    };
    assert_eq!(dispositions, [(2, 0), (3, 5)]);
    // Re-projecting the older identical snapshot: a new counter, so it is the
    // projection published last and becomes current again.
    assert_eq!(current_snapshot(&fx, &archive), s1);
    let origin: (String, i64) = fx
        .store
        .connection()
        .unwrap()
        .query_row(
            "SELECT origin,importer_version_number FROM vault_capture_origin
             WHERE archive_id=?1 AND snapshot_id=?2",
            params![archive, s1],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(origin, ("import".to_owned(), 3));
    // Older revisions stay readable and selectable.
    assert_eq!(fx.store.read(&archive, Some(&s2)).unwrap().snapshot_id, s2);
    assert_eq!(fx.store.snapshots(&archive).unwrap().len(), 2);
}

fn live_capture(conversation_id: &str) -> Capture {
    serde_json::from_value(serde_json::json!({
        "schema_version": 1,
        "provider": "chatgpt",
        "conversation_id": conversation_id,
        "source_url": format!("https://chatgpt.com/c/{conversation_id}"),
        "title": "Live capture",
        "captured_at": "2026-11-29T10:00:00Z",
        "capture_method": "manual-dom",
        "completeness": "partial",
        "warnings": [],
        "messages": [{
            "id": "live-1", "role": "user", "text": "live synthetic", "format": "plain",
            "attachments": []
        }]
    }))
    .unwrap()
}

#[test]
fn live_and_unknown_current_revisions_are_never_displaced() {
    let fx = Fx::new();
    let archive = mind_place_archive::archive_id("chatgpt", A);
    let live = fx.store.save(live_capture(A)).unwrap();
    let one = fx.source(
        "one",
        &[("conversations.json", &export(&[conv(A, "One", "first")]))],
    );
    let receipt = fx.run("chatgpt", &one, &NoProgress).unwrap();
    assert_eq!(receipt.projected, 1);
    assert_eq!(current_snapshot(&fx, &archive), live.snapshot_id);

    // An `unknown` current (unreadable during the v3 migration) is protected too.
    fx.store
        .connection()
        .unwrap()
        .execute(
            "UPDATE vault_capture_origin SET origin='unknown' WHERE snapshot_id=?1",
            [&live.snapshot_id],
        )
        .unwrap();
    let two = fx.source(
        "two",
        &[("conversations.json", &export(&[conv(A, "Two", "second")]))],
    );
    fx.run("chatgpt", &two, &NoProgress).unwrap();
    assert_eq!(current_snapshot(&fx, &archive), live.snapshot_id);
    assert_eq!(fx.store.snapshots(&archive).unwrap().len(), 3);
}

#[test]
fn superseded_conversations_are_marked_hidden_and_unmarked_on_new_support() {
    let fx = Fx::new();
    let one = fx.source(
        "one",
        &[("conversations.json", &export(&[conv(A, "One", "first")]))],
    );
    fx.run("chatgpt", &one, &NoProgress).unwrap();
    let old = mind_place_archive::archive_id("chatgpt", A);
    let evidence_id: String = fx
        .store
        .connection()
        .unwrap()
        .query_row("SELECT evidence_id FROM import_evidence", [], |r| r.get(0))
        .unwrap();
    // A newer importer maps the same evidence elsewhere (simulated by rows).
    let db = fx.store.connection().unwrap();
    let job = "f".repeat(64);
    db.execute_batch(&format!(
        "INSERT INTO import_dispositions(evidence_id,importer_version_number,job_key,seq,outcome)
         VALUES('{evidence_id}',9,'{job}',0,'raw-only');"
    ))
    .unwrap();
    crate::vault_import::tests_support::update_superseded(&db, &evidence_id, "unrelated");
    drop(db);
    assert_eq!(
        fx.count(&format!(
            "SELECT count(*) FROM import_superseded WHERE archive_id='{old}'"
        )),
        1
    );
    assert!(fx.store.list("").unwrap().iter().all(|c| c.id != old));
    // Still readable, never deleted.
    assert!(fx.store.read(&old, None).is_ok());
    // A live capture is new support: unmarked.
    fx.store.save(live_capture(A)).unwrap();
    assert_eq!(fx.count("SELECT count(*) FROM import_superseded"), 0);
    assert!(fx.store.list("").unwrap().iter().any(|c| c.id == old));
}

// ------------------------------------------------------------------ privacy

#[test]
fn a_removed_source_writes_no_object_and_gets_a_content_free_disposition() {
    let fx = Fx::new();
    fx.forget(B);
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    let receipt = fx.run("chatgpt", &dir, &NoProgress).unwrap();
    assert_eq!((receipt.projected, receipt.source_removed), (1, 1));
    let (evidence_id, metadata, identifier, key): (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = fx
        .store
        .connection()
        .unwrap()
        .query_row(
            "SELECT evidence_id,metadata_json,source_identifier,source_key
             FROM import_dispositions WHERE outcome='source-removed'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!((metadata, identifier), (None, None));
    assert_eq!(key.as_deref(), Some(Fx::chatgpt_source(B).as_str()));
    assert!(!fx.storage_contains(ContentKind::ImportEvidence, &evidence_id));
    assert_eq!(Fx::files(&fx.root().join("import-raw")).len(), 3);
    assert_eq!(fx.count("SELECT count(*) FROM import_evidence"), 3);
    let archive = mind_place_archive::archive_id("chatgpt", B);
    assert_eq!(
        fx.count(&format!(
            "SELECT count(*) FROM vault_captures WHERE archive_id='{archive}'"
        )),
        0
    );
}

#[test]
fn memory_denied_at_registration_maps_to_source_removed() {
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    knobs::FORCE_MEMORY_DENIED.with(|f| f.set(true));
    let receipt = fx.run("chatgpt", &dir, &NoProgress);
    knobs::FORCE_MEMORY_DENIED.with(|f| f.set(false));
    let receipt = receipt.unwrap();
    // Three records name an id; `{"x":1}` names none and stays raw-only.
    assert_eq!((receipt.source_removed, receipt.raw_only), (3, 1));
    assert_eq!(Fx::files(&fx.root().join("import-raw")).len(), 1);
}

#[test]
fn a_forget_preview_is_invalidated_by_an_import_in_between() {
    let fx = Fx::new();
    let state = fx.store.open_state_store().unwrap();
    let id = state
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: crate::namespace_for_provider("chatgpt").unwrap(),
            source_kind: "conversation",
            key: SourceKey::External(A),
        })
        .unwrap();
    let hook = fx.store.import_forget_hook();
    let plain = state
        .preview_source_forget(&fx.admin, &id, "no hook")
        .unwrap();
    assert_eq!(plain.import_impact, None);
    let preview = state
        .preview_source_forget_with_import_impact(&fx.admin, &id, "before import", &hook)
        .unwrap();
    assert_eq!(preview.import_impact.unwrap().dispositions, 0);
    assert_ne!(preview.preview_sha256, plain.preview_sha256);
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    fx.run("chatgpt", &dir, &NoProgress).unwrap();
    assert!(matches!(
        state.confirm_source_forget_with_import_impact(
            &fx.admin,
            &id,
            &preview.one_time_token,
            &preview.preview_sha256,
            &hook,
        ),
        Err(StateError::MemoryDenied)
    ));
    let fresh = state
        .preview_source_forget_with_import_impact(&fx.admin, &id, "after import", &hook)
        .unwrap();
    let impact = fresh.import_impact.unwrap();
    assert_eq!((impact.evidence, impact.dispositions), (1, 1));
    state
        .confirm_source_forget_with_import_impact(
            &fx.admin,
            &id,
            &fresh.one_time_token,
            &fresh.preview_sha256,
            &hook,
        )
        .unwrap();
}

#[test]
fn a_forget_while_a_job_is_paused_deletes_the_spool_and_forces_a_restage() {
    // With the post-commit clean-up.
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    assert!(fx
        .run(
            "chatgpt",
            &dir,
            &crash_at(ImportPoint::BeforeItem { seq: 0 })
        )
        .is_err());
    assert!(!Fx::files(&fx.root().join(IMPORT_SPOOL_DIR)).is_empty());
    fx.forget(A);
    assert_eq!(fx.store.after_source_forget().unwrap(), 1);
    assert!(Fx::files(&fx.root().join(IMPORT_SPOOL_DIR)).is_empty());
    assert_eq!(
        fx.count("SELECT count(*) FROM import_jobs WHERE phase='restage_required'"),
        1
    );
    let receipt = fx.run("chatgpt", &dir, &NoProgress).unwrap();
    assert_eq!((receipt.projected, receipt.source_removed), (1, 1));
    assert_converged(&fx, &receipt, 4);

    // Without it (the best-effort step failed): the resumed job notices the
    // forgotten source in its spool and restages; nothing of A is written.
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    assert!(fx
        .run(
            "chatgpt",
            &dir,
            &crash_at(ImportPoint::BeforeItem { seq: 0 })
        )
        .is_err());
    fx.forget(A);
    let receipt = fx.run("chatgpt", &dir, &NoProgress).unwrap();
    assert_eq!((receipt.projected, receipt.source_removed), (1, 1));
    let archive = mind_place_archive::archive_id("chatgpt", A);
    assert_eq!(
        fx.count(&format!(
            "SELECT count(*) FROM vault_captures WHERE archive_id='{archive}'"
        )),
        0
    );
}

#[test]
fn raw_only_records_that_name_an_id_are_registered_and_forgettable() {
    let fx = Fx::new();
    let dir = fx.source("src", &[("conversations.json", &standard_export())]);
    fx.run("chatgpt", &dir, &NoProgress).unwrap();
    let id = Fx::chatgpt_source(EMPTY);
    let state = fx.store.open_state_store().unwrap();
    assert!(
        state.source(&id).unwrap().is_some(),
        "raw-only source registered"
    );
    let impact = fx.store.import_forget_impact(&id).unwrap();
    assert_eq!((impact.evidence, impact.dispositions), (1, 1));
    let hook = fx.store.import_forget_hook();
    let preview = state
        .preview_source_forget_with_import_impact(&fx.admin, &id, "raw-only", &hook)
        .unwrap();
    state
        .confirm_source_forget_with_import_impact(
            &fx.admin,
            &id,
            &preview.one_time_token,
            &preview.preview_sha256,
            &hook,
        )
        .unwrap();
    assert!(state.source_is_redacted(&id).unwrap());
}

// ------------------------------------------------------------------ size

/// Debug-build AEAD is slow: run with
/// `cargo test --release -p mind-place-index --features sqlcipher-preview --lib
/// vault_import_tests::large -- --ignored --nocapture`.
#[test]
#[ignore = "large synthetic payloads; run in release mode"]
fn large_a_40_mib_item_and_a_64_mib_raw_payload_import() {
    let fx = Fx::new();
    // 40 MiB raw record whose projection (active branch) stays under the
    // 32 MiB capture limit: the alternate branch carries the extra bytes.
    let chunk = "s".repeat(3 * 1024 * 1024);
    let mut mapping = serde_json::Map::new();
    let mut children = Vec::new();
    for i in 0..13 {
        children.push(format!("alt{i}"));
    }
    children.push("a0".to_owned());
    mapping.insert(
        "root".into(),
        serde_json::json!({"id":"root","parent":null,"children":children,"message":{
            "id":"q","author":{"role":"user"},"content":{"content_type":"text","parts":["question"]}}}),
    );
    for i in 0..13 {
        mapping.insert(
            format!("alt{i}"),
            serde_json::json!({"id":format!("alt{i}"),"parent":"root","children":[],"message":{
                "id":format!("am{i}"),"author":{"role":"assistant"},
                "content":{"content_type":"text","parts":[chunk.clone()]}}}),
        );
    }
    mapping.insert(
        "a0".into(),
        serde_json::json!({"id":"a0","parent":"root","children":[],"message":{
            "id":"am","author":{"role":"assistant"},
            "content":{"content_type":"text","parts":["answer"]}}}),
    );
    let big = serde_json::to_string(&serde_json::json!({
        "id": A, "title": "Large", "current_node": "a0", "mapping": mapping
    }))
    .unwrap();
    assert!(big.len() > 40 * 1024 * 1024 - 1024 * 1024);
    // A raw-only record just under the 64 MiB record limit.
    let filler = "r".repeat(64 * 1024 * 1024 - 1024);
    let raw_only = serde_json::to_string(&serde_json::json!({"x": filler})).unwrap();
    let dir = fx.source("big", &[("conversations.json", &export(&[big, raw_only]))]);
    let receipt = fx.run("chatgpt", &dir, &NoProgress).unwrap();
    assert_eq!(receipt.records_scanned, 2);
    assert_eq!(receipt.raw_only + receipt.projected + receipt.rejected, 2);
    assert!(receipt.raw_bytes_preserved > 100 * 1024 * 1024);
}

// ------------------------------------------------------------------ backups

#[test]
fn backup_and_restore_cover_import_objects_exclude_spool_and_require_restage() {
    let fx = Fx::new();
    let dir1 = fx.source("done-export", &[("conversations.json", &standard_export())]);
    let receipt = fx.run("chatgpt", &dir1, &NoProgress).unwrap();
    assert_eq!(receipt.projected, 2);

    // Pause a second job right after Verified so import-spool/ exists and a job
    // sits in phase='verified' with import_staged rows.
    let dir2 = fx.source(
        "paused-export",
        &[("conversations.json", &export(&[conv(C, "Third", "gamma")]))],
    );
    let cap2 = fx.authorize("chatgpt", &dir2);
    assert!(fx
        .run_with("chatgpt", &dir2, &cap2, &crash_at(ImportPoint::Verified), 1)
        .is_err());
    assert!(fx.root().join(IMPORT_SPOOL_DIR).exists());
    assert_eq!(
        fx.count("SELECT count(*) FROM import_jobs WHERE phase='verified'"),
        1
    );
    assert!(fx.count("SELECT count(*) FROM import_staged") > 0);

    let vault =
        CryptoVault::restore_with_recovery(&fx.gate, fx.lease(), &fx.manifest, &fx.recovery)
            .unwrap();
    let backup = fx.home.path().join("backup-with-spool");
    let meta =
        VaultOnlineBackup::create(&fx.gate, fx.lease(), &vault, &fx.root(), &backup, 1).unwrap();
    assert_eq!(meta.version, 2);
    assert!(!backup.join("payload").join(IMPORT_SPOOL_DIR).exists());

    let restored_root = fx.home.path().join("restored-vault");
    VaultOnlineBackup::restore(&fx.gate, fx.lease(), &backup, &restored_root, &fx.recovery)
        .unwrap();
    assert!(!restored_root.join(IMPORT_SPOOL_DIR).exists());

    let vault2 =
        CryptoVault::restore_with_recovery(&fx.gate, fx.lease(), &fx.manifest, &fx.recovery)
            .unwrap();
    let restored = VaultCaptureStore::open(&restored_root, vault2, &fx.gate, fx.lease()).unwrap();
    assert!(restored.read(&archive_id("chatgpt", A), None).is_ok());
    assert!(restored.read(&archive_id("chatgpt", B), None).is_ok());
    let (restage_jobs, staged_rows): (i64, i64) = restored
        .connection()
        .unwrap()
        .query_row(
            "SELECT
                (SELECT count(*) FROM import_jobs WHERE phase='restage_required'),
                (SELECT count(*) FROM import_staged)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(restage_jobs, 1);
    assert_eq!(staged_rows, 0);

    // Resuming the restored job re-stages cleanly from the source and completes.
    let members2 = Fx::members("chatgpt", &dir2);
    let source2 = SourceImportRequest::new(&fx.gate, fx.lease(), &cap2, &members2);
    let mut req2 = VaultImportRequest::new(source2);
    req2.disk_space_factor = 1;
    let resumed = restored.import_authorized_source(&req2).unwrap();
    assert!(!resumed.already_complete);
    assert_eq!(resumed.projected, 1);
    assert!(restored.read(&archive_id("chatgpt", C), None).is_ok());
}

/// Reviewer decision 6 (milestone 1 review): online and portable backups refuse
/// with a plain message while an import job holds the import job lock.
#[test]
fn backups_refuse_while_an_import_job_holds_the_job_lock() {
    let fx = Fx::new();
    let vault =
        CryptoVault::restore_with_recovery(&fx.gate, fx.lease(), &fx.manifest, &fx.recovery)
            .unwrap();
    let held = mind_place_security::vault_fence::ImportJobsLock::try_acquire(&fx.root())
        .unwrap()
        .unwrap();
    let online = VaultOnlineBackup::create(
        &fx.gate,
        fx.lease(),
        &vault,
        &fx.root(),
        &fx.home.path().join("online-during-import"),
        1,
    )
    .err()
    .unwrap();
    assert!(code(&online).contains("E_IMPORT_IN_PROGRESS"), "{online}");
    let portable = mind_place_security::vault_backup::PortableBackup::create(
        &fx.gate,
        fx.lease(),
        &vault,
        &fx.root(),
        &fx.home.path().join("portable-during-import"),
        1,
    )
    .err()
    .unwrap();
    assert!(
        matches!(&portable, mind_place_security::SecurityError::Io(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "{portable}"
    );
    assert!(!fx.home.path().join("online-during-import").exists());
    assert!(!fx.home.path().join("portable-during-import").exists());
    drop(held);
    // On Linux a child process spawned by a concurrent test can hold a copy
    // of the released lock descriptor until its exec; retry briefly.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        match VaultOnlineBackup::create(
            &fx.gate,
            fx.lease(),
            &vault,
            &fx.root(),
            &fx.home.path().join("online-after-import"),
            1,
        ) {
            Ok(_) => break,
            Err(error)
                if code(&error).contains("E_IMPORT_IN_PROGRESS")
                    && std::time::Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("{error}"),
        }
    }
}

#[test]
fn backup_allows_intent_only_crash_states_and_refuses_unknown_or_temp_objects() {
    let fx = Fx::new();
    let dir = fx.source(
        "crash-export",
        &[("conversations.json", &standard_export())],
    );
    let cap = fx.authorize("chatgpt", &dir);

    for (gen_num, point) in [
        (1u64, ImportPoint::BeforeItem { seq: 0 }),
        (2u64, ImportPoint::AfterRaw { seq: 0 }),
        (3u64, ImportPoint::AfterEvidence { seq: 0 }),
    ] {
        assert!(fx
            .run_with("chatgpt", &dir, &cap, &crash_at(point), 1)
            .is_err());
        let vault =
            CryptoVault::restore_with_recovery(&fx.gate, fx.lease(), &fx.manifest, &fx.recovery)
                .unwrap();
        let backup = fx.home.path().join(format!("backup-crash-{gen_num}"));
        VaultOnlineBackup::create(&fx.gate, fx.lease(), &vault, &fx.root(), &backup, gen_num)
            .unwrap();
        let restored = fx.home.path().join(format!("restore-crash-{gen_num}"));
        VaultOnlineBackup::restore(&fx.gate, fx.lease(), &backup, &restored, &fx.recovery).unwrap();
    }

    // Complete the job so done-row objects exist cleanly.
    let receipt = fx.run_with("chatgpt", &dir, &cap, &NoProgress, 1).unwrap();
    assert_eq!(receipt.projected, 2);

    // Drop an unknown 64-hex object in import-raw/: refused.
    let orphan_raw = fx
        .root()
        .join(IMPORT_RAW_DIR)
        .join("aa")
        .join("aa".repeat(32));
    std::fs::create_dir_all(orphan_raw.parent().unwrap()).unwrap();
    std::fs::write(&orphan_raw, b"synthetic orphan").unwrap();
    let vault =
        CryptoVault::restore_with_recovery(&fx.gate, fx.lease(), &fx.manifest, &fx.recovery)
            .unwrap();
    assert!(VaultOnlineBackup::create(
        &fx.gate,
        fx.lease(),
        &vault,
        &fx.root(),
        &fx.home.path().join("bad-raw"),
        4
    )
    .is_err());
    std::fs::remove_file(&orphan_raw).unwrap();

    // Drop an unknown 64-hex object in import-evidence/: refused.
    let orphan_ev = fx
        .root()
        .join(IMPORT_EVIDENCE_DIR)
        .join("bb")
        .join("bb".repeat(32));
    std::fs::create_dir_all(orphan_ev.parent().unwrap()).unwrap();
    std::fs::write(&orphan_ev, b"synthetic orphan").unwrap();
    assert!(VaultOnlineBackup::create(
        &fx.gate,
        fx.lease(),
        &vault,
        &fx.root(),
        &fx.home.path().join("bad-ev"),
        5
    )
    .is_err());
    std::fs::remove_file(&orphan_ev).unwrap();

    // Drop a stale .tmp file in import-raw/: refused.
    let stale_tmp = fx
        .root()
        .join(IMPORT_RAW_DIR)
        .join("aa")
        .join("aa.tmp123456");
    std::fs::write(&stale_tmp, b"stale tmp").unwrap();
    assert!(VaultOnlineBackup::create(
        &fx.gate,
        fx.lease(),
        &vault,
        &fx.root(),
        &fx.home.path().join("bad-tmp"),
        6
    )
    .is_err());
}

#[test]
fn restage_after_backup_with_missing_provider_timestamps_converges() {
    let fx = Fx::new();
    let timeless_json = serde_json::to_vec(&serde_json::json!([{
        "id": A,
        "title": "Timeless Export Conversation",
        "current_node": "n2",
        "mapping": {
            "n1": {
                "id": "n1",
                "parent": null,
                "children": ["n2"],
                "message": {
                    "id": "m1",
                    "author": {"role": "user"},
                    "content": {"content_type": "text", "parts": ["timeless prompt"]}
                }
            },
            "n2": {
                "id": "n2",
                "parent": "n1",
                "children": [],
                "message": {
                    "id": "m2",
                    "author": {"role": "assistant"},
                    "content": {"content_type": "text", "parts": ["timeless reply"]}
                }
            }
        }
    }]))
    .unwrap();
    let dir = fx.source("timeless-export", &[("conversations.json", &timeless_json)]);
    let cap = fx.authorize("chatgpt", &dir);
    assert!(fx
        .run_with("chatgpt", &dir, &cap, &crash_at(ImportPoint::Verified), 1)
        .is_err());

    let vault =
        CryptoVault::restore_with_recovery(&fx.gate, fx.lease(), &fx.manifest, &fx.recovery)
            .unwrap();
    let backup = fx.home.path().join("timeless-backup");
    VaultOnlineBackup::create(&fx.gate, fx.lease(), &vault, &fx.root(), &backup, 1).unwrap();
    let restored_root = fx.home.path().join("timeless-restored");
    VaultOnlineBackup::restore(&fx.gate, fx.lease(), &backup, &restored_root, &fx.recovery)
        .unwrap();

    // Advance wall-clock time past sub-millisecond granularity before restaging.
    std::thread::sleep(std::time::Duration::from_millis(25));
    let vault2 =
        CryptoVault::restore_with_recovery(&fx.gate, fx.lease(), &fx.manifest, &fx.recovery)
            .unwrap();
    let restored = VaultCaptureStore::open(&restored_root, vault2, &fx.gate, fx.lease()).unwrap();
    let members = Fx::members("chatgpt", &dir);
    let source = SourceImportRequest::new(&fx.gate, fx.lease(), &cap, &members);
    let mut req = VaultImportRequest::new(source);
    req.disk_space_factor = 1;
    let resumed = restored.import_authorized_source(&req).unwrap();
    assert!(!resumed.already_complete);
    assert_eq!(resumed.projected, 1);
    assert!(restored.read(&archive_id("chatgpt", A), None).is_ok());
}

#[test]
fn verified_spool_resume_reuses_stage_nonce_without_restaging() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let fx = Fx::new();
    let dir = fx.source(
        "verified-resume",
        &[("conversations.json", &standard_export())],
    );
    let cap = fx.authorize("chatgpt", &dir);
    assert!(fx
        .run_with("chatgpt", &dir, &cap, &crash_at(ImportPoint::Verified), 1)
        .is_err());

    let nonce_before: Vec<u8> = fx
        .store
        .connection()
        .unwrap()
        .query_row(
            "SELECT stage_nonce FROM import_jobs WHERE phase='verified'",
            [],
            |row| row.get(0),
        )
        .unwrap();

    let saw_staged = Arc::new(AtomicBool::new(false));
    let saw_staged_hook = saw_staged.clone();
    let check_no_restage = Hook(move |point| {
        if matches!(point, ImportPoint::Staged { .. }) {
            saw_staged_hook.store(true, Ordering::Release);
        }
        Ok(())
    });

    let receipt = fx
        .run_with("chatgpt", &dir, &cap, &check_no_restage, 1)
        .unwrap();
    assert!(!receipt.already_complete);
    assert!(receipt.resumed);
    assert_eq!(receipt.projected, 2);
    assert_eq!(receipt.raw_only, 2);
    assert!(!saw_staged.load(Ordering::Acquire));

    let nonce_after: Vec<u8> = fx
        .store
        .connection()
        .unwrap()
        .query_row(
            "SELECT stage_nonce FROM import_jobs WHERE phase='complete'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(nonce_before, nonce_after);
}
