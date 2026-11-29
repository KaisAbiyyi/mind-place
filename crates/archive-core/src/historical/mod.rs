//! Authorized historical import with raw-evidence preservation (MP-IMPORT-RAW-01).
//!
//! `ArchiveStore::import_authorized_source` publishes the raw bytes of every provider-export
//! record together with its projection, bound to an independently measured source manifest.
//! Design, failure model and threat model: `docs/implementation-plan/2026-11-13-mp-import-raw-01-design.md`.
//! A source may also be a single zip file, streamed without extraction (MP-IMPORT-APP-01,
//! `docs/implementation-plan/2026-11-14-mp-import-app-01-design.md`).
//! Plaintext profile only; the encrypted vault marker fence is enforced before any write.

mod job;
pub mod manifest;
mod zip;

pub use job::{
    available_space, classify_capture, historical_error, job_key, normalized_members, stage_source,
    ImportJobLimits, ImportJobReceipt, ImportMember, ImportPoint, ImportProgress, IncompleteJob,
    ItemOutcome, ItemReceipt, MemberKind, MemberReceipt, NoProgress, SourceImportRequest,
    StageSink, StagedDisposition, StagedItem, StagedRoot, StagingOutcome, IMPORTER_VERSION,
    IMPORTER_VERSION_NUMBER,
};

#[cfg(test)]
mod importer_version_tests {
    use super::{IMPORTER_VERSION, IMPORTER_VERSION_NUMBER};

    /// Design §3: the string and the number are bumped together.
    #[test]
    fn importer_version_string_and_number_move_together() {
        let (family, number) = IMPORTER_VERSION.rsplit_once('/').unwrap();
        assert_eq!(family, "mp-import-raw-01");
        assert_eq!(number, IMPORTER_VERSION_NUMBER.to_string());
        assert_eq!(IMPORTER_VERSION_NUMBER, 2);
    }
}
pub use manifest::{
    entry_matches_provider_layout, is_account_file, is_claude_project_file,
    member_extension_allowed, Interrupt, ManifestEntry, ManifestLimits, SourceManifest,
};
