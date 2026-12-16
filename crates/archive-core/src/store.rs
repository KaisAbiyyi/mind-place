use crate::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use fs2::FileExt;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    thread,
    time::{Duration, Instant},
};

/// Owner-issued import authority plus the independently established job context.
/// This authorizes only legacy plaintext archives; vault markers still fail closed.
pub struct HistoricalImportAuthorization<'a> {
    pub gate: &'a mind_place_security::SecurityGate,
    pub lease: mind_place_security::UnlockLease,
    pub capability: &'a mind_place_security::ImportAuthorizationCapability,
    pub job_id: &'a str,
    pub inventory: &'a ImportSourceInventory,
}

pub const MAX_CAPTURE_BYTES: usize = 32 * 1024 * 1024;
const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct StoredMeta {
    summary: ConversationSummary,
    latest_snapshot: String,
}

fn invalid(text: impl Into<String>) -> ArchiveError {
    ArchiveError::Invalid(text.into())
}
pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(crate) fn hex_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub(crate) fn no_link(path: &Path) -> Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(invalid(
                    "Archive paths cannot be symbolic links or reparse points",
                ));
            }
        }
        if meta.file_type().is_symlink() {
            return Err(invalid("Archive paths cannot be symbolic links"));
        }
    }
    Ok(())
}

pub(crate) fn checked_dir(path: &Path) -> Result<()> {
    no_link(path)?;
    fs::create_dir_all(path)?;
    no_link(path)?;
    Ok(())
}

pub(crate) fn bounded_read(path: &Path, max: usize) -> Result<Vec<u8>> {
    no_link(path)?;
    let file = File::open(path)?;
    if file.metadata()?.len() > max as u64 {
        return Err(invalid("Archive file exceeds its size limit"));
    }
    let mut bytes = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err(invalid("Archive file exceeds its size limit"));
    }
    Ok(bytes)
}

/// Longest wait, in total, for a file that another program holds open (about 3 seconds).
const TRANSIENT_BACKOFF_MS: [u64; 9] = [10, 20, 40, 80, 160, 320, 640, 1000, 1000];

/// True for the Windows errors a virus scanner, indexer or backup tool causes by holding a file
/// open without write/delete sharing: access denied (5), sharing violation (32), lock violation
/// (33). Never true elsewhere.
pub(crate) fn is_transient_sharing(error: &std::io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

/// Runs a file operation again, with a bounded back-off, while it fails with a transient sharing
/// error. Any other error, or the last transient one, is returned unchanged.
pub(crate) fn retry_transient<T>(
    mut operation: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let mut attempt = 0;
    loop {
        match operation() {
            Err(error) if is_transient_sharing(&error) && attempt < TRANSIENT_BACKOFF_MS.len() => {
                thread::sleep(Duration::from_millis(TRANSIENT_BACKOFF_MS[attempt]));
                attempt += 1;
            }
            other => return other,
        }
    }
}

/// Moves a finished temporary file into place, retrying while the target is held open by another
/// program. The temporary file survives a failed attempt, so nothing is rewritten.
pub(crate) fn persist_retry(
    mut file: tempfile::NamedTempFile,
    path: &Path,
    immutable: bool,
) -> std::io::Result<()> {
    let mut attempt = 0;
    loop {
        let outcome = if immutable {
            file.persist_noclobber(path)
        } else {
            file.persist(path)
        };
        match outcome {
            Ok(_) => return Ok(()),
            Err(failed)
                if is_transient_sharing(&failed.error) && attempt < TRANSIENT_BACKOFF_MS.len() =>
            {
                file = failed.file;
                thread::sleep(Duration::from_millis(TRANSIENT_BACKOFF_MS[attempt]));
                attempt += 1;
            }
            Err(failed) => return Err(failed.error),
        }
    }
}

/// `.tmp` plus six alphanumerics: exactly what `tempfile` names the temporary files that
/// `atomic_write` and the import publisher create.
pub(crate) fn is_orphan_temp_name(name: &str) -> bool {
    name.len() == 10
        && name.starts_with(".tmp")
        && name[4..].bytes().all(|b| b.is_ascii_alphanumeric())
}

fn is_real_directory(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.is_dir() && !meta.file_type().is_symlink()
}

/// True when `dir` is `root` or lies below it, and `root`, `dir` and every directory between them
/// is a real directory: no symbolic link, junction or other reparse point at any level. A
/// destructive operation uses this so a linked parent can never redirect it outside the archive.
/// (The check and the later use are not atomic; a process that can rewrite the archive
/// directories concurrently is outside the supported threat model, like for every other archive
/// path check.)
pub(crate) fn is_contained_real_dir(root: &Path, dir: &Path) -> bool {
    let Ok(relative) = dir.strip_prefix(root) else {
        return false;
    };
    let mut current = root.to_path_buf();
    if !is_real_directory(&current) {
        return false;
    }
    for component in relative.components() {
        match component {
            std::path::Component::Normal(part) => current.push(part),
            _ => return false,
        }
        if !is_real_directory(&current) {
            return false;
        }
    }
    true
}

/// Removes leftover temporary files (a process was killed between creating one and moving it into
/// place) from one directory, not recursively. Only regular files with the exact temporary-file
/// name are removed, never links or directories, and only when `dir` is contained in the archive
/// `root` through real directories only ([`is_contained_real_dir`]); otherwise nothing is touched.
/// The caller must hold the lock that serializes every writer of this directory, otherwise a live
/// writer's file could be removed.
pub(crate) fn sweep_temp_files(root: &Path, dir: &Path) -> usize {
    if !is_contained_real_dir(root, dir) {
        return 0;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(is_orphan_temp_name) {
            continue;
        }
        let path = entry.path();
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        if retry_transient(|| fs::remove_file(&path)).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Sweeps a conversation directory and the two subdirectories the store writes into
/// (`captures` for snapshots, `assets` for images). Same locking requirement as
/// [`sweep_temp_files`].
pub(crate) fn sweep_conversation_temp_files(root: &Path, dir: &Path) -> usize {
    sweep_temp_files(root, dir)
        + sweep_temp_files(root, &dir.join("captures"))
        + sweep_temp_files(root, &dir.join("assets"))
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8], immutable: bool) -> Result<()> {
    no_link(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| invalid("Missing archive parent"))?;
    checked_dir(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    persist_retry(file, path, immutable)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

pub(crate) fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

pub fn conversation_id_from_url(source: &str) -> Result<String> {
    let url = url::Url::parse(source)
        .map_err(|_| invalid("Open a saved ChatGPT conversation before capturing"))?;
    if url.scheme() != "https"
        || !matches!(url.host_str(), Some("chatgpt.com" | "chat.openai.com"))
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid("Capture must belong to the official ChatGPT site"));
    }
    for (k, v) in url.query_pairs() {
        if k.to_ascii_lowercase().contains("temporary") && !matches!(v.as_ref(), "false" | "0") {
            return Err(invalid("Temporary Chat is excluded from capture"));
        }
    }
    let parts: Vec<_> = url
        .path()
        .trim_end_matches('/')
        .split('/')
        .filter(|p| !p.is_empty())
        .collect();
    let id = match parts.as_slice() {
        ["c", id] => *id,
        ["g", project, "c", id]
            if project.len() <= 160
                && project
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') =>
        {
            *id
        }
        _ => {
            return Err(invalid(
                "Open a saved ChatGPT conversation before capturing",
            ))
        }
    };
    if !uuid(id) {
        return Err(invalid("Invalid ChatGPT conversation identity"));
    }
    Ok(id.to_ascii_lowercase())
}

fn gemini_conversation_id_from_url(source: &str) -> Result<String> {
    let url = url::Url::parse(source)
        .map_err(|_| invalid("Open a saved Gemini conversation before capturing"))?;
    if url.scheme() != "https"
        || url.host_str() != Some("gemini.google.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid("Capture must belong to the official Gemini site"));
    }
    for (key, value) in url.query_pairs() {
        let key = key.to_ascii_lowercase();
        if ["temporary", "incognito", "private"]
            .iter()
            .any(|needle| key.contains(needle))
            && !matches!(value.to_ascii_lowercase().as_str(), "false" | "0" | "no")
        {
            return Err(invalid(
                "Private Gemini conversations are excluded from capture",
            ));
        }
    }
    let parts: Vec<_> = url
        .path()
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let id = match parts.as_slice() {
        ["app", id] => *id,
        ["u", account, "app", id]
            if !account.is_empty()
                && account.len() <= 3
                && account.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            *id
        }
        _ => return Err(invalid("Open a saved Gemini conversation before capturing")),
    };
    if !(8..=128).contains(&id.len())
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(invalid("Invalid Gemini conversation identity"));
    }
    Ok(id.to_owned())
}

fn claude_conversation_id_from_url(source: &str) -> Result<String> {
    let url = url::Url::parse(source).map_err(|_| invalid("Invalid Claude conversation URL"))?;
    if url.scheme() != "https"
        || url.host_str() != Some("claude.ai")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid(
            "Claude captures require an official saved-conversation URL",
        ));
    }
    let parts: Vec<_> = url.path().split('/').filter(|p| !p.is_empty()).collect();
    let id = match parts.as_slice() {
        ["chat", id] => *id,
        ["project", project, "chat", id] if uuid(project) => *id,
        _ => return Err(invalid("Invalid Claude conversation route")),
    };
    if !uuid(id) {
        return Err(invalid("Invalid Claude conversation identity"));
    }
    Ok(id.to_ascii_lowercase())
}

pub fn validate_capture(c: &mut Capture) -> Result<()> {
    if c.provider == "generic" && c.capture_method == "generic-import" {
        validate_historical_capture(c, "generic")
    } else if c.capture_method == "legacy-import" {
        validate_stored_capture(c)
    } else if c.capture_method == "takeout-import" {
        validate_historical_capture(c, "gemini")
    } else if c.capture_method == "export-import" {
        let provider = if c.provider == "claude" {
            "claude"
        } else {
            "chatgpt"
        };
        validate_historical_capture(c, provider)
    } else {
        validate_live_capture(c)
    }
}

pub fn validate_stored_capture(c: &Capture) -> Result<()> {
    if c.schema_version != 1 {
        return Err(invalid("Unsupported archive schema or provider"));
    }
    match c.provider.as_str() {
        "gemini" => {
            if !matches!(
                c.capture_method.as_str(),
                "manual-dom" | "automatic-dom" | "takeout-import"
            ) {
                return Err(invalid("Invalid Gemini stored capture method"));
            }
        }
        "chatgpt" => {
            if !matches!(
                c.capture_method.as_str(),
                "manual-dom" | "automatic-dom" | "legacy-import" | "export-import"
            ) {
                return Err(invalid("Invalid ChatGPT stored capture method"));
            }
        }
        "generic" => {
            if c.capture_method != "generic-import" || !hex_id(&c.conversation_id) {
                return Err(invalid("Invalid generic source identity or capture method"));
            }
        }
        "claude" => {
            if !matches!(
                c.capture_method.as_str(),
                "manual-dom" | "automatic-dom" | "export-import"
            ) {
                return Err(invalid("Invalid Claude stored capture method"));
            }
        }
        _ => return Err(invalid("Unsupported archive schema or provider")),
    }
    if !matches!(c.completeness.as_str(), "partial" | "complete") {
        return Err(invalid("Invalid completeness value"));
    }
    if c.source_url.len() > 32768 {
        return Err(invalid("Capture URL exceeds its size limit"));
    }
    validate_content_bounds(c)
}

pub fn validate_live_capture(c: &mut Capture) -> Result<()> {
    if c.provider == "generic"
        || matches!(
            c.capture_method.as_str(),
            "legacy-import" | "takeout-import" | "export-import" | "generic-import"
        )
    {
        return Err(invalid(
            "Historical or generic methods not permitted on live capture",
        ));
    }
    if c.schema_version != 1 || !matches!(c.provider.as_str(), "chatgpt" | "gemini" | "claude") {
        return Err(invalid("Unsupported archive schema or provider"));
    }
    // MP-ADR-019 D5: ChatGPT, Gemini and Claude share the same live browser
    // methods. Automatic saving remains loaded-DOM only and always partial.
    if !matches!(c.capture_method.as_str(), "manual-dom" | "automatic-dom") {
        return Err(invalid("Unsupported capture method"));
    }
    if c.completeness != "partial" {
        return Err(invalid(
            "A DOM read cannot prove complete conversation history",
        ));
    }
    if c.source_url.len() > 32768 {
        return Err(invalid("Capture URL exceeds its size limit"));
    }
    let canonical_id = match c.provider.as_str() {
        "chatgpt" => conversation_id_from_url(&c.source_url)?,
        "gemini" => gemini_conversation_id_from_url(&c.source_url)?,
        "claude" => claude_conversation_id_from_url(&c.source_url)?,
        _ => return Err(invalid("Unsupported archive provider")),
    };
    let supplied_id = if matches!(c.provider.as_str(), "chatgpt" | "claude") {
        c.conversation_id.to_ascii_lowercase()
    } else {
        c.conversation_id.clone()
    };
    if canonical_id != supplied_id {
        return Err(invalid(
            "Capture URL and conversation identity do not match",
        ));
    }
    c.conversation_id = canonical_id;
    if c.completeness == "partial" && c.warnings.is_empty() {
        c.warnings
            .push("Only loaded messages were captured; unloaded history may be missing.".into());
    }
    validate_content_bounds(c)
}

pub fn validate_historical_capture(c: &mut Capture, expected_provider: &str) -> Result<()> {
    if c.schema_version != 1 {
        return Err(invalid("Unsupported archive schema version"));
    }
    if c.provider != expected_provider {
        return Err(invalid("Provider mismatch in historical import"));
    }
    if matches!(c.capture_method.as_str(), "manual-dom" | "automatic-dom") {
        return Err(invalid(
            "Live capture methods not permitted on historical import",
        ));
    }
    if !matches!(c.completeness.as_str(), "partial" | "complete") {
        return Err(invalid("Invalid completeness value"));
    }
    if c.source_url.len() > 32768 {
        return Err(invalid("Capture URL exceeds its size limit"));
    }

    match expected_provider {
        "gemini" => {
            if c.capture_method != "takeout-import" {
                return Err(invalid(
                    "Gemini historical import must use takeout-import method",
                ));
            }
            if c.source_url.starts_with("https://gemini.google.com/") {
                let canonical_id = gemini_conversation_id_from_url(&c.source_url)?;
                if c.conversation_id != canonical_id {
                    return Err(invalid(
                        "Capture URL and conversation identity do not match",
                    ));
                }
            } else if let Some(id) = c
                .source_url
                .strip_prefix("mindplace-import://gemini-takeout/")
            {
                if id.is_empty() || c.conversation_id != id {
                    return Err(invalid(
                        "Capture URL and conversation identity do not match",
                    ));
                }
            } else if let Some(sha) = c
                .source_url
                .strip_prefix("mindplace-import://gemini-canvas/")
            {
                if !hex_id(sha) || c.conversation_id != sha {
                    return Err(invalid("Invalid Gemini Canvas identity or content hash"));
                }
            } else {
                return Err(invalid("Invalid Gemini Takeout source URL"));
            }
        }
        "chatgpt" => {
            if c.capture_method != "export-import" {
                return Err(invalid(
                    "ChatGPT historical import must use export-import method",
                ));
            }
            if c.source_url.starts_with("https://chatgpt.com/")
                || c.source_url.starts_with("https://chat.openai.com/")
            {
                let canonical_id = conversation_id_from_url(&c.source_url)?;
                if c.conversation_id.to_ascii_lowercase() != canonical_id {
                    return Err(invalid(
                        "Capture URL and conversation identity do not match",
                    ));
                }
                c.conversation_id = canonical_id;
            } else if let Some(id) = c
                .source_url
                .strip_prefix("mindplace-import://chatgpt-export/")
            {
                if !uuid(id) {
                    return Err(invalid("Invalid ChatGPT export conversation UUID"));
                }
                if c.conversation_id.to_ascii_lowercase() != id.to_ascii_lowercase() {
                    return Err(invalid(
                        "Capture URL and conversation identity do not match",
                    ));
                }
                c.conversation_id = id.to_ascii_lowercase();
            } else {
                return Err(invalid("Invalid ChatGPT export source URL"));
            }
        }
        "claude" => {
            if c.capture_method != "export-import" {
                return Err(invalid(
                    "Claude historical import must use export-import method",
                ));
            }
            if c.source_url.starts_with("https://claude.ai/") {
                let canonical_id = claude_conversation_id_from_url(&c.source_url)?;
                if c.conversation_id.to_ascii_lowercase() != canonical_id {
                    return Err(invalid(
                        "Capture URL and conversation identity do not match",
                    ));
                }
                c.conversation_id = canonical_id;
            } else if let Some(id) = c
                .source_url
                .strip_prefix("mindplace-import://claude-export/")
            {
                if !uuid(id) {
                    return Err(invalid("Invalid Claude export conversation UUID"));
                }
                if c.conversation_id.to_ascii_lowercase() != id.to_ascii_lowercase() {
                    return Err(invalid(
                        "Capture URL and conversation identity do not match",
                    ));
                }
                c.conversation_id = id.to_ascii_lowercase();
            } else {
                return Err(invalid("Invalid Claude export source URL"));
            }
        }
        "generic" => {
            if c.capture_method != "generic-import" || !hex_id(&c.conversation_id) {
                return Err(invalid("Invalid generic source identity or capture method"));
            }
            if c.source_url != format!("mindplace-import://generic/{}", c.conversation_id) {
                return Err(invalid("Capture URL and generic identity do not match"));
            }
        }
        _ => return Err(invalid("Unsupported historical import provider")),
    }

    if c.completeness == "partial" && c.warnings.is_empty() {
        c.warnings
            .push("Only partial conversation history was available in export.".into());
    }
    validate_content_bounds(c)
}

fn validate_content_bounds(c: &Capture) -> Result<()> {
    if c.title.trim().is_empty() || c.title.len() > 1024 {
        return Err(invalid("Conversation title is missing or too long"));
    }
    crate::parse_rfc3339(&c.captured_at).ok_or_else(|| invalid("Invalid capture timestamp"))?;
    for timestamp in [
        c.conversation_created_at.as_deref(),
        c.conversation_updated_at.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        crate::parse_rfc3339(timestamp)
            .ok_or_else(|| invalid("Invalid provider conversation timestamp"))?;
    }
    if c.messages.is_empty() || c.messages.len() > 10_000 {
        return Err(invalid(
            "Capture must contain between 1 and 10000 loaded messages",
        ));
    }
    if c.warnings.len() > 32 || c.warnings.iter().any(|w| w.len() > 2048) {
        return Err(invalid("Too many or oversized capture warnings"));
    }
    let mut ids = HashSet::new();
    for m in &c.messages {
        if m.id.is_empty() || m.id.len() > 256 || !ids.insert(&m.id) {
            return Err(invalid("Missing or duplicate message identity"));
        }
        if !matches!(m.role.as_str(), "user" | "assistant" | "system" | "tool")
            || !matches!(m.format.as_str(), "plain" | "markdown")
        {
            return Err(invalid("Unsupported message role or text format"));
        }
        if m.text.len() > MAX_MESSAGE_BYTES
            || m.model.as_ref().is_some_and(|s| s.len() > 256)
            || m.attachments.len() > 100
        {
            return Err(invalid("Message exceeds its size limit"));
        }
        if let Some(time) = &m.authored_at {
            crate::parse_rfc3339(time).ok_or_else(|| invalid("Invalid message timestamp"))?;
        }
        for a in &m.attachments {
            if a.id.is_empty()
                || a.id.len() > 256
                || a.name.len() > 1024
                || a.mime_type.len() > 128
                || a.source_url.as_ref().is_some_and(|s| s.len() > 32768)
                || a.unavailable_reason
                    .as_ref()
                    .is_some_and(|s| s.len() > 2048)
                || a.alt.as_ref().is_some_and(|s| s.len() > 2048)
                || a.caption.as_ref().is_some_and(|s| s.len() > 2048)
                || a.source_domain.as_ref().is_some_and(|s| s.len() > 253)
            {
                return Err(invalid("Attachment metadata exceeds its size limit"));
            }
            if a.data_url.is_some() && a.asset_path.is_some() {
                return Err(invalid(
                    "An attachment cannot supply both inline and archive paths",
                ));
            }
        }
    }
    if serde_json::to_vec(c)?.len() > MAX_CAPTURE_BYTES {
        return Err(invalid("Capture exceeds the 32 MiB limit"));
    }
    Ok(())
}

fn image_kind(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some(("image/jpeg", "jpg"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(("image/gif", "gif"))
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

fn asset_name(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(hash, ext)| hex_id(hash) && matches!(ext, "png" | "jpg" | "gif" | "webp"))
}
fn observation_time(time: &str) -> i64 {
    crate::parse_rfc3339(time)
        .map(|t| (t.unix_timestamp_nanos() / 1_000_000) as i64)
        .unwrap_or(i64::MIN)
}

fn parsed_timestamp(time: &str) -> Option<time::OffsetDateTime> {
    crate::parse_rfc3339(time)
}

/// The date a chat itself carries (provider update time, else newest authored
/// message, else provider creation time) with where it came from. Never the
/// time Mind Place saved it, and never invented.
pub fn original_conversation_date(capture: &Capture) -> (Option<String>, Option<String>) {
    if let Some(updated_at) = capture
        .conversation_updated_at
        .as_deref()
        .filter(|value| parsed_timestamp(value).is_some())
    {
        return (Some(updated_at.to_owned()), Some("provider-updated".into()));
    }

    if let Some((_, authored_at)) = capture
        .messages
        .iter()
        .filter_map(|message| {
            let authored_at = message.authored_at.as_deref()?;
            Some((parsed_timestamp(authored_at)?, authored_at))
        })
        .max_by(|(left, _), (right, _)| left.cmp(right))
    {
        return (
            Some(authored_at.to_owned()),
            Some("message-authored".into()),
        );
    }

    if let Some(created_at) = capture
        .conversation_created_at
        .as_deref()
        .filter(|value| parsed_timestamp(value).is_some())
    {
        return (Some(created_at.to_owned()), Some("provider-created".into()));
    }

    (None, None)
}

fn summary_date_order(a: &ConversationSummary, b: &ConversationSummary) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    // Dated chats first, newest chat time first. A chat without its own date
    // (common for Gemini) is never ranked by when it was saved, so an old chat
    // saved today cannot jump above dated ones; undated chats follow, newest
    // save first.
    let chat_date =
        |item: &ConversationSummary| item.conversation_date.as_deref().and_then(parsed_timestamp);
    let date_order = match (chat_date(a), chat_date(b)) {
        (Some(a_date), Some(b_date)) => b_date.cmp(&a_date),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => parsed_timestamp(&b.captured_at).cmp(&parsed_timestamp(&a.captured_at)),
    };
    date_order
        .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        .then_with(|| a.title.cmp(&b.title))
        .then_with(|| a.id.cmp(&b.id))
}

impl ArchiveStore {
    pub(crate) fn initialize(&self) -> Result<()> {
        checked_dir(&self.root)?;
        checked_dir(&self.root.join("conversations"))
    }

    pub(crate) fn lock(&self) -> Result<File> {
        // Recheck at the serialization boundary: a vault marker may have been
        // provisioned after a desktop process opened this legacy store.
        self.ensure_not_encrypted_vault()?;
        let path = self.root.join(".archive.lock");
        no_link(&path)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        let start = Instant::now();
        loop {
            match file.try_lock_exclusive() {
                Ok(()) => return Ok(file),
                Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                    if start.elapsed() > Duration::from_secs(15) {
                        return Err(invalid("Archive is busy; try saving again"));
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    pub(crate) fn conversation_dir(&self, id: &str) -> Result<PathBuf> {
        if !hex_id(id) {
            return Err(invalid("Invalid archive identity"));
        }
        let dir = self.root.join("conversations").join(id);
        no_link(&dir)?;
        Ok(dir)
    }

    pub fn save(&self, mut capture: Capture) -> Result<SaveReceipt> {
        validate_capture(&mut capture)?;
        if matches!(
            capture.capture_method.as_str(),
            "takeout-import" | "export-import"
        ) {
            return Err(invalid(
                "Historical imports cannot be saved through ordinary save; use authorized historical import entry point",
            ));
        }
        self.save_validated(capture)
    }

    /// The former unauthenticated entry point is retained as a fail-closed shim.
    /// Callers must use `save_authorized_historical_import` with owner authority.
    pub fn save_historical_import(
        &self,
        _capture: Capture,
        _expected_provider: &str,
    ) -> Result<SaveReceipt> {
        Err(invalid("Owner import authorization is required"))
    }

    pub fn save_authorized_historical_import(
        &self,
        mut capture: Capture,
        authorization: &HistoricalImportAuthorization<'_>,
    ) -> Result<SaveReceipt> {
        let auth = authorization;
        self.require_same_owner(auth.gate)?;
        let verify = || {
            auth.gate
                .verify_import_capability_bound(
                    auth.lease,
                    auth.capability,
                    &auth.inventory.provider,
                    auth.job_id,
                    &auth.inventory.source_root,
                    &auth.inventory.manifest_sha256,
                )
                .map_err(|_| invalid("Owner import authorization is invalid or revoked"))
        };
        verify()?;
        validate_historical_capture(&mut capture, &auth.inventory.provider)?;
        let _lock = self.lock()?;
        auth.gate
            .with_verified_import_capability_bound(
                auth.lease,
                auth.capability,
                &auth.inventory.provider,
                auth.job_id,
                &auth.inventory.source_root,
                &auth.inventory.manifest_sha256,
                || self.save_under_lock(capture),
            )
            .map_err(|_| invalid("Owner import authorization is invalid or revoked"))?
    }

    /// An unlocked gate for another profile must never authorize this archive.
    pub(crate) fn require_same_owner(
        &self,
        gate: &mind_place_security::SecurityGate,
    ) -> Result<()> {
        let expected_config = self
            .root
            .parent()
            .ok_or_else(|| invalid("Missing archive owner root"))?
            .join("security-v1.json");
        if fs::canonicalize(gate.config_path())? != fs::canonicalize(expected_config)? {
            return Err(invalid("Import authority belongs to another archive owner"));
        }
        Ok(())
    }

    fn save_validated(&self, capture: Capture) -> Result<SaveReceipt> {
        let _lock = self.lock()?;
        self.save_under_lock(capture)
    }

    pub(crate) fn save_under_lock(&self, mut capture: Capture) -> Result<SaveReceipt> {
        if capture.provider == "generic" {
            // A generic locator is meaningful only when its immutable raw source exists.
            // Do not accept a fabricated generic capture without preserved evidence.
            let raw = self
                .root
                .join("imports")
                .join("generic")
                .join(format!("{}.raw", capture.conversation_id));
            no_link(&self.root.join("imports"))?;
            no_link(&self.root.join("imports").join("generic"))?;
            let raw_bytes = bounded_read(&raw, crate::MAX_GENERIC_IMPORT_BYTES)?;
            if digest(&raw_bytes) != capture.conversation_id {
                return Err(invalid(
                    "Generic capture has no matching preserved raw source",
                ));
            }
        }
        let id = crate::identity::archive_id(&capture.provider, &capture.conversation_id);
        let dir = self.conversation_dir(&id)?;
        checked_dir(&dir)?;
        checked_dir(&dir.join("assets"))?;
        checked_dir(&dir.join("captures"))?;
        // Validate all supplied images before writing any; references are never fetched.
        // Same per-capture total as VaultCaptureStore (MAX_INLINE_IMAGE_TOTAL_BYTES).
        let mut assets = Vec::new();
        let mut inline_total = 0usize;
        for m in &mut capture.messages {
            for a in &mut m.attachments {
                if let Some(data) = a.data_url.take() {
                    let (name, bytes) = decode_inline_image(&data, &a.mime_type)?;
                    inline_total = inline_total.saturating_add(bytes.len());
                    if inline_total > MAX_INLINE_IMAGE_TOTAL_BYTES {
                        return Err(invalid("Inline images exceed the 16 MiB capture limit"));
                    }
                    a.asset_path = Some(name.clone());
                    assets.push((name, bytes));
                } else if let Some(name) = &a.asset_path {
                    if !asset_name(name) {
                        return Err(invalid("Invalid archive asset path"));
                    }
                    self.asset(&id, name)?;
                }
            }
        }
        for (name, bytes) in assets {
            let path = dir.join("assets").join(name);
            if !path.exists() {
                atomic_write(&path, &bytes, true)?;
            } else {
                no_link(&path)?;
            }
        }
        // The observation time does not make an otherwise identical manual capture a new revision.
        let snapshot_id = crate::identity::snapshot_identity(&capture)?;
        let raw_path = dir.join("captures").join(format!("{snapshot_id}.jsonl"));
        let unchanged = raw_path.exists();
        if unchanged {
            capture = serde_json::from_slice(&bounded_read(&raw_path, MAX_CAPTURE_BYTES + 1)?)?;
        } else {
            let mut raw = serde_json::to_vec(&capture)?;
            raw.push(b'\n');
            atomic_write(&raw_path, &raw, true)?;
        }
        // Importing old evidence must not replace the current manual capture in the reader.
        let historical_export = matches!(
            capture.capture_method.as_str(),
            "export-import" | "takeout-import"
        );
        let prior = if (capture.capture_method == "legacy-import" || historical_export)
            && dir.join("meta.json").exists()
        {
            Some(self.read(&id, None)?)
        } else {
            None
        };
        let keep_prior = prior.as_ref().is_some_and(|p| {
            let live = matches!(
                p.capture.capture_method.as_str(),
                "manual-dom" | "automatic-dom"
            );
            // A provider export never displaces a live capture. A newer export of the same
            // conversation still becomes the latest snapshot (its time is not an observation).
            live || (!historical_export
                && observation_time(&p.capture.captured_at)
                    >= observation_time(&capture.captured_at))
        });
        let (current, current_snapshot) = if keep_prior {
            let p = prior.unwrap();
            (p.capture, p.snapshot_id)
        } else {
            (capture.clone(), snapshot_id.clone())
        };
        let (mut conversation_date, mut date_source) = original_conversation_date(&current);
        // A smaller loaded DOM window (manual or automatic) must not discard an already
        // evidenced source date. Raw revisions retain only the exact loaded window; the
        // selected date stays local.
        if matches!(
            current.capture_method.as_str(),
            "manual-dom" | "automatic-dom"
        ) && dir.join("meta.json").exists()
        {
            let prior_meta: StoredMeta =
                serde_json::from_slice(&bounded_read(&dir.join("meta.json"), 128 * 1024)?)?;
            let prior_date = prior_meta
                .summary
                .conversation_date
                .as_deref()
                .and_then(parsed_timestamp);
            let current_date = conversation_date.as_deref().and_then(parsed_timestamp);
            if prior_date.is_some() && (current_date.is_none() || prior_date > current_date) {
                conversation_date = prior_meta.summary.conversation_date;
                date_source = prior_meta.summary.date_source;
            }
        }
        let summary = ConversationSummary {
            id: id.clone(),
            conversation_id: current.conversation_id.clone(),
            provider: current.provider.clone(),
            title: current.title.clone(),
            source_url: current.source_url.clone(),
            conversation_date,
            date_source,
            captured_at: current.captured_at.clone(),
            message_count: current.messages.len(),
            snapshot_count: self.snapshots(&id)?.len(),
            completeness: current.completeness.clone(),
            warnings: current.warnings.clone(),
        };
        atomic_write(
            &dir.join("conversation.md"),
            markdown(&current).as_bytes(),
            false,
        )?;
        let searchable = format!(
            "{}\n{}",
            current.title,
            current
                .messages
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
        atomic_write(&dir.join("search.txt"), searchable.as_bytes(), false)?;
        atomic_write(
            &dir.join("meta.json"),
            &serde_json::to_vec(&StoredMeta {
                summary,
                latest_snapshot: current_snapshot,
            })?,
            false,
        )?;
        Ok(SaveReceipt {
            ok: true,
            id,
            snapshot_id,
            message_count: capture.messages.len(),
            unchanged,
            completeness: capture.completeness,
            warnings: capture.warnings,
        })
    }

    pub fn read(&self, id: &str, snapshot: Option<&str>) -> Result<Conversation> {
        let dir = self.conversation_dir(id)?;
        let meta: StoredMeta =
            serde_json::from_slice(&bounded_read(&dir.join("meta.json"), 128 * 1024)?)?;
        let snapshot = snapshot.unwrap_or(&meta.latest_snapshot);
        let capture = self.read_capture(id, snapshot)?;
        let mut summary = meta.summary;
        summary.captured_at = capture.captured_at.clone();
        summary.title = capture.title.clone();
        (summary.conversation_date, summary.date_source) = original_conversation_date(&capture);
        summary.message_count = capture.messages.len();
        summary.completeness = capture.completeness.clone();
        summary.warnings = capture.warnings.clone();
        Ok(Conversation {
            summary,
            capture,
            snapshot_id: snapshot.to_owned(),
        })
    }

    fn read_capture(&self, id: &str, snapshot: &str) -> Result<Capture> {
        if !hex_id(snapshot) {
            return Err(invalid("Invalid capture snapshot identity"));
        }
        let dir = self.conversation_dir(id)?;
        no_link(&dir.join("captures"))?;
        serde_json::from_slice(&bounded_read(
            &dir.join("captures").join(format!("{snapshot}.jsonl")),
            MAX_CAPTURE_BYTES + 1,
        )?)
        .map_err(Into::into)
    }

    fn backfill_summary_date(
        &self,
        id: &str,
        latest_snapshot: &str,
        summary: &mut ConversationSummary,
    ) -> Result<()> {
        let has_date = summary
            .conversation_date
            .as_deref()
            .and_then(parsed_timestamp)
            .is_some();
        if has_date && summary.date_source.is_some() {
            return Ok(());
        }
        let capture = self.read_capture(id, latest_snapshot)?;
        let (date, source) = original_conversation_date(&capture);
        if !has_date {
            summary.conversation_date = date.clone();
        }
        if !has_date || summary.date_source.is_none() {
            summary.date_source = source;
        }
        Ok(())
    }

    pub fn snapshots(&self, id: &str) -> Result<Vec<SnapshotSummary>> {
        let dir = self.conversation_dir(id)?.join("captures");
        no_link(&dir)?;
        if !dir.exists() {
            return Ok(vec![]);
        }
        let mut out = vec![];
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().and_then(|s| s.to_str()) != Some("jsonl") {
                continue;
            }
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or_else(|| invalid("Invalid snapshot filename"))?;
            if !hex_id(name) {
                continue;
            }
            let c: Capture = serde_json::from_slice(&bounded_read(&path, MAX_CAPTURE_BYTES + 1)?)?;
            out.push(SnapshotSummary {
                snapshot_id: name.into(),
                captured_at: c.captured_at,
                message_count: c.messages.len(),
                completeness: c.completeness,
            });
        }
        out.sort_by(|a, b| {
            b.captured_at
                .cmp(&a.captured_at)
                .then_with(|| a.snapshot_id.cmp(&b.snapshot_id))
        });
        Ok(out)
    }

    fn list_entry(&self, path: &Path, query: &str) -> Result<Option<ConversationSummary>> {
        let Some(id) = path.file_name().and_then(|s| s.to_str()) else {
            return Ok(None);
        };
        if !hex_id(id) {
            return Ok(None);
        }
        no_link(path)?;
        if !path.join("meta.json").exists() {
            return Ok(None);
        }
        let meta: StoredMeta =
            serde_json::from_slice(&bounded_read(&path.join("meta.json"), 128 * 1024)?)?;
        if !query.is_empty() && !meta.summary.title.to_lowercase().contains(query) {
            let text = String::from_utf8(bounded_read(
                &path.join("search.txt"),
                MAX_CAPTURE_BYTES + 2048,
            )?)
            .map_err(|_| invalid("Search index is not UTF-8"))?;
            if !text.to_lowercase().contains(query) {
                return Ok(None);
            }
        }
        let mut summary = meta.summary;
        self.backfill_summary_date(id, &meta.latest_snapshot, &mut summary)?;
        Ok(Some(summary))
    }

    pub fn list(&self, query: &str) -> Result<Vec<ConversationSummary>> {
        if query.len() > 1024 {
            return Err(invalid("Search query is too long"));
        }
        let query = query.trim().to_lowercase();
        let directory = self.root.join("conversations");
        no_link(&directory)?;
        let paths = fs::read_dir(directory)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<std::io::Result<Vec<_>>>()?;

        // Cold Windows archive reads can be dominated by thousands of tiny
        // metadata + legacy-date reads. Bound concurrency rather than opening
        // an unbounded number of files or keeping every snapshot in memory.
        // Each worker retains the existing per-path no-link and size checks.
        let workers = thread::available_parallelism()
            .map(|n| n.get().min(8))
            .unwrap_or(1);
        let mut out = if paths.len() < 160 || workers <= 1 {
            let mut items = Vec::new();
            for path in &paths {
                if let Some(item) = self.list_entry(path, &query)? {
                    items.push(item);
                }
            }
            items
        } else {
            thread::scope(|scope| -> Result<Vec<ConversationSummary>> {
                let batch = paths.len().div_ceil(workers);
                let handles = paths
                    .chunks(batch)
                    .map(|chunk| {
                        let query = query.as_str();
                        scope.spawn(move || -> Result<Vec<ConversationSummary>> {
                            let mut items = Vec::new();
                            for path in chunk {
                                if let Some(item) = self.list_entry(path, query)? {
                                    items.push(item);
                                }
                            }
                            Ok(items)
                        })
                    })
                    .collect::<Vec<_>>();
                let mut items = Vec::new();
                for handle in handles {
                    items.extend(
                        handle
                            .join()
                            .map_err(|_| invalid("Archive listing worker failed"))??,
                    );
                }
                Ok(items)
            })?
        };
        out.sort_by(summary_date_order);
        Ok(out)
    }

    pub fn export(&self, id: &str) -> Result<ExportResult> {
        self.export_snapshot(id, None)
    }

    pub fn export_snapshot(&self, id: &str, snapshot: Option<&str>) -> Result<ExportResult> {
        let _lock = self.lock()?;
        let read = self.read(id, snapshot)?;
        let markdown = markdown(&read.capture);
        let dir = self.root.join("exports");
        checked_dir(&dir)?;
        for message in &read.capture.messages {
            for attachment in &message.attachments {
                if let Some(name) = &attachment.asset_path {
                    self.asset(id, name)?;
                    let bytes = bounded_read(
                        &self.conversation_dir(id)?.join("assets").join(name),
                        MAX_IMAGE_BYTES,
                    )?;
                    let assets = dir.join("assets");
                    checked_dir(&assets)?;
                    let target = assets.join(name);
                    if !target.exists() {
                        atomic_write(&target, &bytes, true)?;
                    } else {
                        no_link(&target)?;
                    }
                }
            }
        }
        let name = match snapshot {
            Some(snapshot) => format!("{id}-{snapshot}.md"),
            None => format!("{id}.md"),
        };
        let path = dir.join(name);
        atomic_write(&path, markdown.as_bytes(), false)?;
        Ok(ExportResult {
            path: path.display().to_string(),
            markdown,
        })
    }

    pub fn asset(&self, id: &str, name: &str) -> Result<AssetResult> {
        if !asset_name(name) {
            return Err(invalid("Invalid archive asset path"));
        }
        let dir = self.conversation_dir(id)?.join("assets");
        no_link(&dir)?;
        let bytes = bounded_read(&dir.join(name), MAX_IMAGE_BYTES)?;
        verified_image_asset(name, &bytes)
    }
}

/// Shared plaintext-in-memory validation for legacy and encrypted image reads.
/// Never fetch a URL or trust a filename/MIME without byte and digest checks.
/// Total decoded inline image bytes one live capture may carry (MP-ADR-019 D4).
pub const MAX_INLINE_IMAGE_TOTAL_BYTES: usize = 16 * 1024 * 1024;

/// Decode and verify one browser-supplied inline raster image. Returns the
/// content-addressed archive asset name (`<sha256>.<ext>`) and the bytes. The
/// declared data URL type and attachment MIME type must both match the magic
/// bytes; only PNG, JPEG, GIF and WebP up to 8 MiB are accepted.
pub fn decode_inline_image(data: &str, declared_mime: &str) -> Result<(String, Vec<u8>)> {
    if data.len() > MAX_IMAGE_BYTES * 4 / 3 + 128 {
        return Err(invalid("Inline image exceeds the 8 MiB limit"));
    }
    let (prefix, encoded) = data
        .split_once(',')
        .ok_or_else(|| invalid("Invalid inline image"))?;
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| invalid("Invalid inline image encoding"))?;
    let (mime, ext) = image_kind(&bytes)
        .ok_or_else(|| invalid("Only PNG, JPEG, GIF and WebP image data may be stored inline"))?;
    if prefix != format!("data:{mime};base64")
        || declared_mime != mime
        || bytes.len() > MAX_IMAGE_BYTES
    {
        return Err(invalid("Invalid inline image type or size"));
    }
    Ok((format!("{}.{}", digest(&bytes), ext), bytes))
}

pub fn verified_image_asset(name: &str, bytes: &[u8]) -> Result<AssetResult> {
    if !asset_name(name) || bytes.len() > MAX_IMAGE_BYTES {
        return Err(invalid("Invalid archive asset path or size"));
    }
    let (mime, ext) = image_kind(bytes).ok_or_else(|| invalid("Invalid archive image type"))?;
    if name != format!("{}.{}", digest(bytes), ext) {
        return Err(invalid("Archive image digest does not match its identity"));
    }
    Ok(AssetResult {
        mime_type: mime.into(),
        data_url: format!("data:{mime};base64,{}", STANDARD.encode(bytes)),
    })
}

pub fn markdown(c: &Capture) -> String {
    let title = c.title.replace(['\r', '\n'], " ");
    let (conversation_date, date_source) = original_conversation_date(c);
    let mut out = format!("# {title}\n\nSource: {}\n", c.source_url);
    if let (Some(date), Some(source)) = (conversation_date.as_deref(), date_source.as_deref()) {
        let label = match source {
            "provider-updated" => "Updated by provider",
            "message-authored" => "Last message authored",
            _ => "Created by provider",
        };
        out.push_str(&format!("\nOriginal conversation date ({label}): {date}\n"));
    }
    if let Some(created_at) = c
        .conversation_created_at
        .as_deref()
        .filter(|_| date_source.as_deref() != Some("provider-created"))
    {
        out.push_str(&format!(
            "\nConversation created by provider: {created_at}\n"
        ));
    }
    out.push_str(&format!(
        "\nCaptured: {}\n\nCapture: {} ({})\n",
        c.captured_at, c.capture_method, c.completeness
    ));
    for warning in &c.warnings {
        out.push_str(&format!("\n> {}\n", warning.replace(['\r', '\n'], " ")));
    }
    for m in &c.messages {
        let label = match m.role.as_str() {
            "user" => "User",
            "assistant" => "Assistant",
            "system" => "System",
            _ => "Tool",
        };
        out.push_str(&format!("\n## {label}\n\n{}\n", m.text));
        for a in &m.attachments {
            let name = a.name.replace(['\r', '\n', '[', ']'], " ");
            if let Some(path) = &a.asset_path {
                out.push_str(&format!("\n![{name}](assets/{path})\n"));
            } else {
                out.push_str(&format!(
                    "\nAttachment: {name} — {}\n",
                    a.unavailable_reason
                        .as_deref()
                        .unwrap_or("original media not stored locally")
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod transient_and_sweep_tests {
    use super::*;
    use std::cell::Cell;

    fn os_error(code: i32) -> std::io::Error {
        std::io::Error::from_raw_os_error(code)
    }

    #[test]
    fn only_windows_sharing_errors_are_transient() {
        for code in [5, 32, 33] {
            assert_eq!(
                is_transient_sharing(&os_error(code)),
                cfg!(windows),
                "{code}"
            );
        }
        assert!(!is_transient_sharing(&os_error(2)));
        assert!(!is_transient_sharing(&std::io::Error::other("x")));
    }

    #[test]
    fn a_transient_error_is_retried_until_it_clears_and_other_errors_are_not() {
        let calls = Cell::new(0);
        let result = retry_transient(|| {
            calls.set(calls.get() + 1);
            if calls.get() < 3 {
                Err(os_error(32))
            } else {
                Ok(7)
            }
        });
        if cfg!(windows) {
            assert_eq!(result.unwrap(), 7);
            assert_eq!(calls.get(), 3);
        } else {
            assert!(result.is_err());
            assert_eq!(calls.get(), 1);
        }
        let calls = Cell::new(0);
        let result: std::io::Result<()> = retry_transient(|| {
            calls.set(calls.get() + 1);
            Err(os_error(2))
        });
        assert_eq!(result.unwrap_err().raw_os_error(), Some(2));
        assert_eq!(calls.get(), 1, "a missing file is not transient");
    }

    #[test]
    fn the_retry_is_bounded() {
        let calls = Cell::new(0);
        let started = Instant::now();
        let result: std::io::Result<()> = retry_transient(|| {
            calls.set(calls.get() + 1);
            Err(os_error(5))
        });
        assert!(result.is_err());
        if cfg!(windows) {
            assert_eq!(calls.get(), TRANSIENT_BACKOFF_MS.len() + 1);
            assert!(started.elapsed() < Duration::from_secs(10));
        } else {
            assert_eq!(calls.get(), 1);
        }
    }

    #[test]
    fn only_the_exact_temp_file_name_pattern_is_an_orphan() {
        for name in [".tmpAbC123", ".tmp000000", ".tmpzzzzzZ"] {
            assert!(is_orphan_temp_name(name), "{name}");
        }
        for name in [
            ".tmpAbC12",
            ".tmpAbC1234",
            "tmpAbC123",
            ".tmp-bad12",
            ".tmp.json1",
            "x.tmpAbC123",
            "",
        ] {
            assert!(!is_orphan_temp_name(name), "{name}");
        }
    }

    #[test]
    fn the_sweep_removes_regular_orphan_files_only_and_does_not_recurse() {
        let dir = tempfile::tempdir().unwrap();
        let orphan = dir.path().join(".tmpAbC123");
        let keep_file = dir.path().join("meta.json");
        let keep_dir = dir.path().join(".tmpDir123");
        let nested = keep_dir.join(".tmpNest123");
        fs::write(&orphan, b"x").unwrap();
        fs::write(&keep_file, b"x").unwrap();
        fs::create_dir(&keep_dir).unwrap();
        fs::write(&nested, b"x").unwrap();
        assert_eq!(sweep_temp_files(dir.path(), dir.path()), 1);
        assert!(!orphan.exists() && keep_file.exists() && keep_dir.is_dir() && nested.exists());
        assert_eq!(sweep_temp_files(dir.path(), &dir.path().join("missing")), 0);
        // A directory outside the root is never swept, even with the exact name inside.
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join(".tmpOut123"), b"x").unwrap();
        assert_eq!(sweep_temp_files(dir.path(), outside.path()), 0);
        assert!(outside.path().join(".tmpOut123").exists());
    }
}
