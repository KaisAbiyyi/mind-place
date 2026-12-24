//! What Settings may truthfully say about search (MP-R1-WP09.8, U8), and
//! whether the next update may look at one chat only.
//!
//! Desktop updates of the archive search index go through `update`. An import
//! syncs on its own and only reports a failure, with `record_failure`. A failure
//! is remembered until a complete pass succeeds.
use mind_place_index::{IndexError, Result};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub(crate) struct SearchState {
    running: AtomicUsize,
    failed: AtomicBool,
    /// No complete pass has succeeded yet, or one failed: chats other than the
    /// one just saved may be missing.
    behind: AtomicBool,
}

/// One archive is open per process.
pub(crate) static SEARCH: SearchState = SearchState::new();

struct Running<'a>(&'a AtomicUsize);
impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl SearchState {
    const fn new() -> Self {
        Self {
            running: AtomicUsize::new(0),
            failed: AtomicBool::new(false),
            behind: AtomicBool::new(true),
        }
    }

    pub(crate) fn needs_complete_pass(&self) -> bool {
        self.behind.load(Ordering::SeqCst)
    }

    /// Run one update. `complete` means every chat is compared.
    pub(crate) fn update<T>(
        &self,
        complete: bool,
        operation: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        self.running.fetch_add(1, Ordering::SeqCst);
        let _running = Running(&self.running);
        let result = operation();
        match &result {
            Ok(_) if complete => {
                self.failed.store(false, Ordering::SeqCst);
                self.behind.store(false, Ordering::SeqCst);
            }
            Ok(_) => {}
            // Lock stopped it: nothing is wrong, the next unlock runs a pass.
            Err(IndexError::Revoked) => self.behind.store(true, Ordering::SeqCst),
            Err(error) => self.record_failure(error.code()),
        }
        result
    }

    pub(crate) fn record_failure(&self, code: &str) {
        self.failed.store(true, Ordering::SeqCst);
        self.behind.store(true, Ordering::SeqCst);
        crate::app_log::record("MP_SEARCH_UPDATE_FAILED", code);
    }

    pub(crate) fn label(&self) -> &'static str {
        if self.running.load(Ordering::SeqCst) > 0 {
            "updating"
        } else if self.failed.load(Ordering::SeqCst) {
            "attention"
        } else {
            "ready"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_is_shown_until_a_complete_pass_succeeds() {
        let state = SearchState::new();
        assert!(state.needs_complete_pass());
        state
            .update(true, || {
                assert_eq!(state.label(), "updating");
                Ok(())
            })
            .unwrap();
        assert_eq!(state.label(), "ready");
        assert!(!state.needs_complete_pass());

        let _ = state.update(false, || Err::<(), _>(IndexError::InvalidIndex));
        assert_eq!(state.label(), "attention");
        assert!(state.needs_complete_pass());
        state.update(false, || Ok(())).unwrap();
        assert_eq!(state.label(), "attention", "one chat does not repair it");
        state.update(true, || Ok(())).unwrap();
        assert_eq!(state.label(), "ready");
    }

    #[test]
    fn a_lock_is_not_a_failure_but_the_next_pass_is_complete() {
        let state = SearchState::new();
        state.update(true, || Ok(())).unwrap();
        let _ = state.update(false, || Err::<(), _>(IndexError::Revoked));
        assert_eq!(state.label(), "ready");
        assert!(state.needs_complete_pass());
    }
}
