//! MP-R1-WP01 phase 2 / MP-IMPORT-L1 local qualification harness (owner-run,
//! disposable archive or disposable encrypted vault).
//!
//! Runs `import_authorized_source` on a real export folder or `.zip` into a new,
//! empty, disposable directory under a throwaway security gate created inside
//! that directory. Prints **counts and structural names only**: never prints
//! titles, message text, identifiers, or paths outside candidate export member names.
//! See `docs/qualification/MP-R1-WP01-import-trio-local-runbook.md`.
//!
//! ```text
//! cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- \
//!     --vault <chatgpt|gemini|claude> <export folder or .zip> <new empty disposable directory>
//! ```
//!
//! The example name differs from the plaintext harness in `mind-place-archive`
//! (`import_trio_local`): examples of different workspace crates share
//! `target/<profile>/examples/`, so equal names overwrite each other.

use mind_place_archive::historical::{
    ImportJobLimits, ImportMember, ManifestLimits, MemberKind, NoProgress, SourceImportRequest,
    SourceManifest,
};
use mind_place_archive::importers::gemini_takeout::GeminiTakeoutParser;
use mind_place_archive::ArchiveStore;
use mind_place_index::vault_archive::VaultCaptureStore;
use mind_place_index::vault_import::{content_free_category, VaultImportRequest};
use mind_place_security::vault::CryptoVault;
use mind_place_security::SecurityGate;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

type BoxError = Box<dyn std::error::Error>;

fn main() -> Result<(), BoxError> {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let mut vault_mode = false;
    let mut positional = Vec::new();
    for arg in raw_args {
        if arg == "--vault" {
            vault_mode = true;
        } else {
            positional.push(arg);
        }
    }
    let [provider, source, scratch] = positional.as_slice() else {
        return Err(
            "usage: import_trio_local_vault [--vault] <chatgpt|gemini|claude> <export folder or .zip> <new empty directory>"
                .into(),
        );
    };
    let provider = provider.as_str();
    if !matches!(provider, "chatgpt" | "gemini" | "claude") {
        return Err("provider must be chatgpt, gemini or claude".into());
    }
    let source = std::fs::canonicalize(source)?;
    let scratch = PathBuf::from(scratch);
    refuse_unless_disposable(&scratch, &source)?;
    std::fs::create_dir_all(&scratch)?;
    let scratch = std::fs::canonicalize(&scratch)?;

    // Throwaway gate with a random credential; never touches the real profile.
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(|_| "no OS randomness")?;
    let gate = SecurityGate::open(scratch.join("security-v1.json"))?;
    gate.initialize(&secret)?;
    let lease = gate.require_unlocked()?;

    let started = Instant::now();
    let manifest = SourceManifest::measure(&source, ManifestLimits::default())?;
    let members: Vec<ImportMember> = manifest
        .candidate_members(provider)
        .into_iter()
        .filter_map(|entry| {
            MemberKind::for_member(provider, &entry.path).map(|kind| ImportMember {
                path: entry.path.clone(),
                kind,
            })
        })
        .collect();
    println!(
        "mode={} source_kind={} files={} bytes={} measure_ms={}",
        if vault_mode { "vault" } else { "legacy" },
        manifest.source_kind(),
        manifest.total_files(),
        manifest.total_bytes(),
        started.elapsed().as_millis()
    );
    println!("candidate_members={}", members.len());
    for member in &members {
        println!("  member {:?} kind={:?}", member.path, member.kind);
    }
    if members.is_empty() {
        println!("RESULT=BLOCKED no candidate member found (record the export layout, folder names only)");
        return Ok(());
    }

    if vault_mode {
        let result = run_vault_qualification(
            &gate, lease, &secret, provider, &source, &manifest, &members, &scratch,
        );
        // The vault's privacy and import-job lock sentinels live outside the
        // run directory by design (outside the profile). This vault is
        // disposable: remove them when idle and empty, so deleting the run
        // directory leaves nothing behind.
        match mind_place_security::vault_fence::remove_idle_disposable_vault_locks(
            &scratch.join("encrypted-vault-v1"),
        ) {
            Ok(removed) => println!("lock_sentinels_removed={removed}"),
            Err(_) => println!("lock_sentinels_removed=failed (remove .mp9c-*.lock beside the run directory by hand)"),
        }
        result
    } else {
        run_legacy_qualification(
            &gate, lease, &secret, provider, &source, &manifest, &members, &scratch,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn run_vault_qualification(
    gate: &SecurityGate,
    lease: mind_place_security::UnlockLease,
    secret: &[u8],
    provider: &str,
    source: &Path,
    manifest: &SourceManifest,
    members: &[ImportMember],
    scratch: &Path,
) -> Result<(), BoxError> {
    let vault_root = scratch.join("encrypted-vault-v1");
    let (crypto, _recovery, vault_manifest) = CryptoVault::provision(gate, lease)?;
    vault_manifest.persist_new(&vault_root)?;
    let store = VaultCaptureStore::open(&vault_root, crypto, gate, lease)?;
    let write_gate = Mutex::new(());

    let mut receipts = Vec::new();
    for run in 1..=2 {
        let cap = gate.authorize_import_session(
            lease,
            secret,
            provider,
            source,
            *manifest.sha256(),
            Duration::from_secs(3600),
        )?;
        let mut src = SourceImportRequest::new(gate, lease, &cap, members);
        src.progress = &NoProgress;
        src.limits = ImportJobLimits::default();
        let mut req = VaultImportRequest::new(src);
        req.index_write_gate = Some(&write_gate);
        let started = Instant::now();
        let receipt = store.import_authorized_source(&req)?;
        let _ = gate.revoke_import_job(cap.job_id());
        println!(
            "run={run} already_complete={} resumed={} ms={} scanned={} projected={} raw_only={} rejected={} source_removed={} raw_bytes_preserved={} index_sync={:?}",
            receipt.already_complete,
            receipt.resumed,
            started.elapsed().as_millis(),
            receipt.records_scanned,
            receipt.projected,
            receipt.raw_only,
            receipt.rejected,
            receipt.source_removed,
            receipt.raw_bytes_preserved,
            receipt.index_sync,
        );
        receipts.push(receipt);
    }

    let first = &receipts[0];
    let audit = store.verify_import_integrity_for_harness(&first.job_key, provider)?;
    println!("raw_only_or_rejected_reasons (from encrypted dispositions):");
    for (reason, count) in &audit.reason_categories {
        println!("  {count:>6}  {reason}");
    }

    let conversations = store.list("")?;
    let mut completeness: BTreeMap<String, u64> = BTreeMap::new();
    let mut warnings: BTreeMap<String, u64> = BTreeMap::new();
    for summary in &conversations {
        *completeness
            .entry(summary.completeness.clone())
            .or_default() += 1;
        for warning in &summary.warnings {
            *warnings.entry(content_free_category(warning)).or_default() += 1;
        }
    }
    println!(
        "vault_conversations={} completeness={completeness:?}",
        conversations.len()
    );
    println!("warning_categories:");
    for (warning, count) in &warnings {
        println!("  {count:>6}  {warning}");
    }
    println!(
        "vault_objects raw={} raw_hash_mismatch={} evidence={} evidence_mismatch={} archive={} archive_mismatch={}",
        audit.raw_objects,
        audit.raw_hash_mismatch,
        audit.evidence_objects,
        audit.evidence_mismatch,
        audit.archive_objects,
        audit.archive_mismatch
    );
    if provider == "gemini" {
        const MIN_SHAPE_COUNT: u64 = 3;
        let mut other = 0u64;
        println!("gemini_unread_time_line_shapes (distinct cards):");
        for (shape, count) in &audit.gemini_unread_time_shapes {
            if *count >= MIN_SHAPE_COUNT {
                println!("  {count:>6}  {shape}");
            } else {
                other += count;
            }
        }
        if other > 0 {
            println!("  {other:>6}  other (shapes seen fewer than {MIN_SHAPE_COUNT} times)");
        }
    }

    let index_stats = store.open_index_store()?.stats()?;
    println!(
        "index_stats sources={} revisions={} chunks={}",
        index_stats.sources, index_stats.revisions, index_stats.chunks
    );

    let pass = audit.raw_hash_mismatch == 0
        && audit.evidence_mismatch == 0
        && audit.archive_mismatch == 0
        && receipts[1].already_complete
        && first.records_scanned
            == first.projected + first.raw_only + first.rejected + first.source_removed
        && conversations.len() as u64 <= first.projected
        && (first.projected == 0 || !conversations.is_empty());
    println!(
        "RESULT={}",
        if pass {
            "PASS (encrypted vault harness checks only; review the counts)"
        } else {
            "FAIL"
        }
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_legacy_qualification(
    gate: &SecurityGate,
    lease: mind_place_security::UnlockLease,
    secret: &[u8],
    provider: &str,
    source: &Path,
    manifest: &SourceManifest,
    members: &[ImportMember],
    scratch: &Path,
) -> Result<(), BoxError> {
    let store = ArchiveStore::open(scratch.join("archive-v1"))?;
    let mut receipts = Vec::new();
    for run in 1..=2 {
        let cap = gate.authorize_import_session(
            lease,
            secret,
            provider,
            source,
            *manifest.sha256(),
            Duration::from_secs(3600),
        )?;
        let mut request = SourceImportRequest::new(gate, lease, &cap, members);
        request.progress = &NoProgress;
        request.limits = ImportJobLimits::default();
        let started = Instant::now();
        let receipt = store.import_authorized_source(&request)?;
        let _ = gate.revoke_import_job(cap.job_id());
        println!(
            "run={run} already_complete={} ms={} scanned={} imported={} deduplicated={} raw_only={} rejected={} raw_blobs_new={} raw_bytes_preserved={}",
            receipt.already_complete,
            started.elapsed().as_millis(),
            receipt.records_scanned,
            receipt.imported,
            receipt.deduplicated,
            receipt.raw_only,
            receipt.rejected,
            receipt.raw_blobs_new,
            receipt.raw_bytes_preserved
        );
        receipts.push(receipt);
    }
    let first = &receipts[0];
    for member in &first.members {
        println!(
            "  member_receipt {:?} bytes={} records={} unpreserved_bytes={}",
            member.path, member.bytes, member.records, member.unpreserved_bytes
        );
    }
    let mut reasons: BTreeMap<String, u64> = BTreeMap::new();
    for item in &first.exceptions {
        *reasons
            .entry(content_free_category(
                item.reason.as_deref().unwrap_or("(none)"),
            ))
            .or_default() += 1;
    }
    println!(
        "raw_only_or_rejected_reasons (first {} listed, {} omitted):",
        first.exceptions.len(),
        first.exceptions_omitted
    );
    for (reason, count) in &reasons {
        println!("  {count:>6}  {reason}");
    }
    let conversations = store.list("")?;
    let mut completeness: BTreeMap<String, u64> = BTreeMap::new();
    let mut warnings: BTreeMap<String, u64> = BTreeMap::new();
    for summary in &conversations {
        *completeness
            .entry(summary.completeness.clone())
            .or_default() += 1;
        for warning in &summary.warnings {
            *warnings.entry(content_free_category(warning)).or_default() += 1;
        }
    }
    println!(
        "archive_conversations={} completeness={completeness:?}",
        conversations.len()
    );
    println!("warning_categories:");
    for (warning, count) in &warnings {
        println!("  {count:>6}  {warning}");
    }
    let (blobs, corrupt) = verify_raw_blobs(&scratch.join("archive-v1/imports/raw"))?;
    println!("raw_blobs={blobs} raw_blobs_hash_mismatch={corrupt}");
    if provider == "gemini" {
        const MIN_SHAPE_COUNT: u64 = 3;
        let shapes = unread_time_line_shapes(&scratch.join("archive-v1/imports/raw"))?;
        let mut other = 0u64;
        println!("gemini_unread_time_line_shapes (distinct cards):");
        for (shape, count) in &shapes {
            if *count >= MIN_SHAPE_COUNT {
                println!("  {count:>6}  {shape}");
            } else {
                other += count;
            }
        }
        if other > 0 {
            println!("  {other:>6}  other (shapes seen fewer than {MIN_SHAPE_COUNT} times)");
        }
    }

    let pass = corrupt == 0
        && receipts[1].already_complete
        && first.records_scanned
            == first.imported + first.deduplicated + first.raw_only + first.rejected
        && conversations.len() as u64 == first.imported;
    println!(
        "RESULT={}",
        if pass {
            "PASS (harness checks only; review the counts)"
        } else {
            "FAIL"
        }
    );
    Ok(())
}

fn refuse_unless_disposable(scratch: &Path, source: &Path) -> Result<(), BoxError> {
    if scratch.exists() && std::fs::read_dir(scratch)?.next().is_some() {
        return Err("the disposable directory must be new or empty".into());
    }
    let parent = match scratch.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(parent) => std::fs::canonicalize(parent)?,
        None => std::fs::canonicalize(std::env::current_dir()?)?,
    };
    if parent.starts_with(source) {
        return Err("the disposable directory must not be inside the export".into());
    }
    if let Ok(real) = mind_place_archive::data_root() {
        if let Some(app) = real.parent().and_then(|p| std::fs::canonicalize(p).ok()) {
            if parent.starts_with(&app) {
                return Err("refusing to write inside the real Mind Place data directory".into());
            }
        }
    }
    Ok(())
}

fn unread_time_line_shapes(root: &Path) -> Result<BTreeMap<String, u64>, BoxError> {
    let mut tally = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let card = std::fs::read(&path)?;
            if let Some(shape) = GeminiTakeoutParser::unread_time_line_shape(&card) {
                *tally.entry(shape).or_default() += 1;
            }
        }
    }
    Ok(tally)
}

fn verify_raw_blobs(root: &Path) -> Result<(u64, u64), BoxError> {
    let (mut blobs, mut corrupt) = (0, 0);
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            blobs += 1;
            if format!("{:x}", Sha256::digest(std::fs::read(&path)?)) != name {
                corrupt += 1;
            }
        }
    }
    Ok((blobs, corrupt))
}
