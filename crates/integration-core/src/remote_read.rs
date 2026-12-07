//! MP-R1-WP09 (MP-ADR-018 Amendment 1, layer 3): what the cloud tier adds on
//! top of the shared, grant-scoped raw reads.
//!
//! * `memory_search` snippets are cut from the **masked whole message**
//!   ([`masked_snippet`]), never from the index's own snippet, which is cut
//!   and highlighted from unmasked text and could carry a secret in pieces.
//! * `memory_fetch` is bounded more tightly than on the local tier
//!   ([`check_cloud_fetch`]): no whole-revision reads and at most
//!   [`CLOUD_MAX_FETCH_BYTES`] of text per call.
//!
//! Masking itself lives in [`crate::secret_shield`]; the owner's per-client
//! read grants remain the real boundary.
use crate::{IntegrationError, Result};
use mind_place_index::{FetchGranularity, FetchRequest, QueryTerm};

/// Largest `budget.max_bytes` a cloud `memory_fetch` may ask for (the local
/// tier allows 256 KiB). A larger request is refused, not clamped, so the
/// cursor contract (same request, same budget) stays exact.
pub const CLOUD_MAX_FETCH_BYTES: usize = 64 * 1024;

/// Target length of a cloud search snippet, in bytes of masked text (a mask
/// marker cut by the window is kept whole, so a snippet may run a few bytes
/// over).
pub const REMOTE_SNIPPET_BYTES: usize = 240;

/// The start of every Secret-Shield marker.
const MARKER_OPEN: &str = "[masked";

/// Refuses cloud fetches the local tier would allow: a whole-revision read,
/// or a byte budget above [`CLOUD_MAX_FETCH_BYTES`]. Refused like any other
/// invalid argument (`400`), before any archive byte is read.
pub(crate) fn check_cloud_fetch(request: &FetchRequest) -> Result<()> {
    if request.granularity == FetchGranularity::Revision
        || request.budget.max_bytes > CLOUD_MAX_FETCH_BYTES
    {
        return Err(IntegrationError::InvalidArguments);
    }
    Ok(())
}

/// A snippet for a cloud search hit, cut from `masked` (the whole message
/// after Secret-Shield). The window is placed at the first query word found
/// in the masked text, or at the start of the message when none is (for
/// example when the query matched inside something that is now a marker).
/// Since the text was masked before the cut, no window can hold a piece of
/// a masked secret; a marker the window would cut is kept whole.
pub(crate) fn masked_snippet(masked: &str, queries: &[QueryTerm]) -> String {
    let anchor = first_word_match(masked, queries).unwrap_or(0);
    let lead = REMOTE_SNIPPET_BYTES / 3;
    let mut start = floor_boundary(masked, anchor.saturating_sub(lead));
    if start > 0 {
        // Start on a word when one begins close by.
        if let Some(space) = masked[start..anchor].find(char::is_whitespace) {
            start += space;
        }
    }
    let mut end = floor_boundary(masked, (start + REMOTE_SNIPPET_BYTES).min(masked.len()));
    if end < masked.len() {
        if let Some(space) = masked[start.max(anchor)..end].rfind(char::is_whitespace) {
            end = start.max(anchor) + space;
        }
    }
    start = widen_start_to_marker(masked, start);
    end = widen_end_to_marker(masked, end);
    let mut out = String::with_capacity(end - start + 8);
    if start > 0 {
        out.push('…');
    }
    let mut last_space = start > 0;
    for ch in masked[start..end].trim().chars() {
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    if end < masked.len() {
        if out.ends_with(' ') {
            out.pop();
        }
        out.push('…');
    }
    out
}

/// Byte offset of the earliest query word (two or more characters) that
/// starts a word in `text`, compared without ASCII case.
fn first_word_match(text: &str, queries: &[QueryTerm]) -> Option<usize> {
    let haystack = text.to_ascii_lowercase();
    let mut best: Option<usize> = None;
    for query in queries {
        let raw = match query {
            QueryTerm::Text(text) => text.as_str(),
            QueryTerm::Weighted(weighted) => weighted.text.as_str(),
        };
        for word in raw.split(|c: char| !c.is_alphanumeric()) {
            if word.chars().count() < 2 {
                continue;
            }
            let needle = word.to_ascii_lowercase();
            let mut from = 0;
            while let Some(found) = haystack[from..].find(&needle) {
                let at = from + found;
                let starts_word = haystack[..at]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric());
                if starts_word {
                    best = Some(best.map_or(at, |b| b.min(at)));
                    break;
                }
                from = at + needle.len();
            }
        }
    }
    best
}

fn floor_boundary(text: &str, mut at: usize) -> usize {
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The `[` of the marker that `at` falls strictly inside, if any.
fn enclosing_marker(text: &str, at: usize) -> Option<usize> {
    let open = text[..at].rfind('[')?;
    (text[open..].starts_with(MARKER_OPEN) && !text[open..at].contains(']')).then_some(open)
}

/// If `start` falls inside a marker, moves it back to the marker's `[`.
fn widen_start_to_marker(text: &str, start: usize) -> usize {
    enclosing_marker(text, start).unwrap_or(start)
}

/// If `end` falls inside a marker, moves it forward past the marker's `]`.
fn widen_end_to_marker(text: &str, end: usize) -> usize {
    match enclosing_marker(text, end) {
        Some(_) => text[end..]
            .find(']')
            .map_or(text.len(), |close| end + close + 1),
        None => end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret_shield::{mask_text, MASK_PRIVATE_URL, MASK_SECRET};

    fn q(text: &str) -> Vec<QueryTerm> {
        vec![QueryTerm::Text(text.to_owned())]
    }

    #[test]
    fn short_message_is_shown_whole_and_masked() {
        let key = format!("{}{}", "sk-proj-", "AbCdEfGhIjKlMnOpQrStUvWxYz0123");
        let raw = format!("Coffee set to 18 grams.\nKey {key} at http://nas.local/x ok");
        let (masked, _) = mask_text(&raw);
        let snippet = masked_snippet(&masked, &q("coffee"));
        assert!(snippet.starts_with("Coffee set to 18 grams. Key"));
        assert!(snippet.contains(MASK_SECRET) && snippet.contains(MASK_PRIVATE_URL));
        assert!(!snippet.contains("AbCdEf") && !snippet.contains("nas.local"));
        assert!(!snippet.contains('…'));
    }

    #[test]
    fn long_message_is_windowed_around_the_first_query_word() {
        let filler = "lorem ipsum dolor sit amet ".repeat(40);
        let masked = format!("{filler}the espresso grind is fine {filler}");
        let snippet = masked_snippet(&masked, &q("Espresso"));
        assert!(snippet.contains("the espresso grind is fine"), "{snippet}");
        assert!(snippet.starts_with('…') && snippet.ends_with('…'));
        assert!(
            snippet.len() <= REMOTE_SNIPPET_BYTES + 8,
            "{}",
            snippet.len()
        );
    }

    #[test]
    fn a_query_inside_a_masked_secret_falls_back_to_the_start() {
        let tail = "AbCdEfGhIjKlMnOpQrStUvWxYz0123";
        let raw = format!(
            "{}{}{tail} trailing words",
            "lead words ".repeat(30),
            "sk-proj-"
        );
        let (masked, count) = mask_text(&raw);
        assert_eq!(count, 1);
        for query in [tail, "proj", &tail[4..12]] {
            let snippet = masked_snippet(&masked, &q(query));
            assert!(snippet.starts_with("lead words"), "{query}");
            assert!(!snippet.contains(&tail[..6]), "{query}");
        }
    }

    #[test]
    fn a_window_never_cuts_a_marker() {
        let masked = format!(
            "{}{MASK_PRIVATE_URL} {}",
            "a ".repeat(REMOTE_SNIPPET_BYTES / 2 - 4),
            "b ".repeat(200)
        );
        let snippet = masked_snippet(&masked, &q("zzz"));
        let opens = snippet.matches(MARKER_OPEN).count();
        let whole = snippet.matches(MASK_PRIVATE_URL).count();
        assert_eq!(opens, whole, "{snippet}");
        // Start inside a marker: widened back to its bracket.
        let text = format!("x {MASK_SECRET} y");
        assert_eq!(widen_start_to_marker(&text, 6), 2);
        assert_eq!(widen_end_to_marker(&text, 6), 2 + MASK_SECRET.len());
    }

    #[test]
    fn multibyte_text_is_cut_on_char_boundaries() {
        let masked = "kopi susu ☕ ".repeat(60);
        let snippet = masked_snippet(&masked, &q("susu"));
        assert!(snippet.contains("susu"));
    }

    #[test]
    fn cloud_fetch_bounds() {
        let mut request = FetchRequest::default();
        assert!(check_cloud_fetch(&request).is_ok());
        request.budget.max_bytes = CLOUD_MAX_FETCH_BYTES;
        assert!(check_cloud_fetch(&request).is_ok());
        request.budget.max_bytes = CLOUD_MAX_FETCH_BYTES + 1;
        assert!(check_cloud_fetch(&request).is_err());
        request.budget.max_bytes = 1024;
        request.granularity = FetchGranularity::Revision;
        assert!(check_cloud_fetch(&request).is_err());
        request.granularity = FetchGranularity::Window;
        assert!(check_cloud_fetch(&request).is_ok());
    }
}
