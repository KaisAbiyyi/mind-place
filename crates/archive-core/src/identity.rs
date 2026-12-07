//! The one shared identity implementation for archived conversations.
//!
//! Used by the plaintext `ArchiveStore`, the RAW-01 import publisher and the
//! encrypted `VaultCaptureStore` (index-core), so an id recorded before a
//! projection is exactly the id any store computes (MP-R1-WP01 phase 2, §6).
//! Changing either function changes every stored id: never do that.
use crate::{Capture, Result};
use sha2::{Digest, Sha256};

/// Stable archive identity of a conversation: lowercase hex
/// `SHA-256("<provider>:<conversation_id>")`.
pub fn archive_id(provider: &str, conversation_id: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("{provider}:{conversation_id}").as_bytes())
    )
}

/// Snapshot identity of a capture: lowercase hex SHA-256 of its JSON with an
/// empty `captured_at`. The observation time does not make an otherwise
/// identical capture a new revision.
pub fn snapshot_identity(capture: &Capture) -> Result<String> {
    let mut identity = capture.clone();
    identity.captured_at.clear();
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&identity)?)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Golden values: these ids are stored in every existing archive and
    /// vault catalog. They must never change.
    #[test]
    fn identity_functions_match_golden_values() {
        assert_eq!(
            archive_id("chatgpt", "123e4567-e89b-12d3-a456-426614174000"),
            GOLDEN_ARCHIVE_ID
        );
        assert_eq!(
            archive_id("chatgpt", "123e4567-e89b-12d3-a456-426614174000"),
            format!(
                "{:x}",
                Sha256::digest(b"chatgpt:123e4567-e89b-12d3-a456-426614174000")
            )
        );
        let capture = golden_capture("2026-10-26T03:00:00Z");
        let snapshot = snapshot_identity(&capture).unwrap();
        assert_eq!(snapshot, GOLDEN_SNAPSHOT_ID);
        // The observation time is not part of the identity.
        assert_eq!(
            snapshot_identity(&golden_capture("2027-01-01T00:00:00Z")).unwrap(),
            snapshot
        );
        let mut changed = capture.clone();
        changed.title.push('!');
        assert_ne!(snapshot_identity(&changed).unwrap(), snapshot);
    }

    const GOLDEN_ARCHIVE_ID: &str =
        "ef9e5c9d3760f7fb4396e7fca0d86df9bdbd057e7dbb91d6e55d592b512d6aae";
    const GOLDEN_SNAPSHOT_ID: &str =
        "78eef310f85d994fd6fd65b2f2dda9bd3bc061378afe8fc3eb931ec18568716f";

    fn golden_capture(at: &str) -> Capture {
        serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "provider": "chatgpt",
            "conversation_id": "123e4567-e89b-12d3-a456-426614174000",
            "source_url": "https://chatgpt.com/c/123e4567-e89b-12d3-a456-426614174000",
            "title": "Synthetic MP-9B Capture",
            "captured_at": at,
            "capture_method": "manual-dom",
            "completeness": "partial",
            "warnings": ["synthetic DOM fixture"],
            "messages": [{
                "id": "synthetic-1",
                "role": "user",
                "text": "This is entirely synthetic evidence.",
                "format": "plain",
                "attachments": []
            }]
        }))
        .unwrap()
    }
}
