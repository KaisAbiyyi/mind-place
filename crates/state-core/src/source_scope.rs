//! MP-ADR-018 Amendment 2: which saved chats one read may see.
use std::collections::BTreeSet;

/// The source scope of one read. Redaction is enforced separately in every
/// case. There is deliberately no conversion from an empty or missing list to
/// "everything": each variant is chosen by name, and every `match` on it lists
/// all of them.
#[derive(Clone, Copy, Debug)]
pub enum SourceScope<'a> {
    /// The owner, or an eligible local app: every source.
    All,
    /// Exactly these sources (per-chat grants).
    Only(&'a BTreeSet<String>),
    /// A confirmed web app: every source except these private ones.
    Except(&'a BTreeSet<String>),
}

impl SourceScope<'_> {
    /// Whether this one chat is in scope.
    pub fn permits(self, source_id: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(allowed) => allowed.contains(source_id),
            Self::Except(private) => !private.contains(source_id),
        }
    }
}
