//! MP-ADR-018 Amendment 2 (MP-R1-WP09.9): the one private list shared by every
//! web app, and the owner's per-app confirmation of the sharing step.
//!
//! No schema change: a private chat is one `settings` row
//! (`remote_private:v1:<canonical source id>`), and a confirmation is one row
//! of `client_capabilities` that no closed capability query matches. Every
//! change raises the policy revision of every web app in the same transaction,
//! so a read in progress fails closed. A malformed or oversized list is an
//! error, never an empty list.
use crate::client_read_grants::valid_source;
use crate::clients::{audit, bump_policy};
use crate::source_redaction::source_is_redacted;
use crate::{valid_id, ClientCapability, Result, StateError, StateStore};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::collections::BTreeSet;

/// Reserved state-id prefix of every web (cloud-tier) app registration.
pub const WEB_CLIENT_ID_PREFIX: &str = "client:v1:cloud:";
pub const MAX_PRIVATE_SOURCES: usize = 10_000;
const PREFIX: &str = "remote_private:v1:";
const ROW_VALUE: &str = "{\"private\":true}";
const CONFIRMED: &str = "remote_sharing_confirmed:v1";

/// What the state knows about one web app's reading, taken in the same
/// snapshot as its credential and policy revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebSharing {
    /// The owner finished the sharing step for this app.
    pub confirmed: bool,
    /// Chats hidden from every web app.
    pub private: BTreeSet<String>,
}

pub(crate) fn load_private_sources(db: &Connection) -> Result<BTreeSet<String>> {
    let mut statement = db.prepare(
        "SELECT key,value_json FROM settings WHERE substr(key,1,?1)=?2 ORDER BY key LIMIT ?3",
    )?;
    let rows = statement.query_map(
        params![
            PREFIX.len() as i64,
            PREFIX,
            (MAX_PRIVATE_SOURCES + 1) as i64
        ],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    )?;
    let mut private = BTreeSet::new();
    for row in rows {
        let (key, value) = row?;
        let source = key.strip_prefix(PREFIX).ok_or(StateError::Corrupt)?;
        if !valid_source(source) || value != ROW_VALUE {
            return Err(StateError::Corrupt);
        }
        private.insert(source.to_owned());
    }
    if private.len() > MAX_PRIVATE_SOURCES {
        return Err(StateError::Corrupt);
    }
    Ok(private)
}

pub(crate) fn sharing_confirmed(db: &Connection, client_id: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM client_capabilities
         WHERE client_id=?1 AND capability=?2 AND revoked_at IS NULL)",
        params![client_id, CONFIRMED],
        |r| r.get(0),
    )
    .map_err(StateError::from)
}

fn valid_list(sources: &[String]) -> Result<()> {
    if sources.len() > MAX_PRIVATE_SOURCES || !sources.iter().all(|id| valid_source(id)) {
        return Err(StateError::InvalidValue);
    }
    Ok(())
}

/// Applies the changes and returns `(newly private, shared again)`.
fn apply(tx: &Transaction<'_>, add: &[String], remove: &[String]) -> Result<(usize, usize)> {
    let mut removed = 0usize;
    for source in remove {
        removed += tx.execute(
            "DELETE FROM settings WHERE key=?1",
            [format!("{PREFIX}{source}")],
        )?;
    }
    let mut added = 0usize;
    for source in add {
        added += tx.execute(
            "INSERT INTO settings(key,value_json) VALUES(?1,?2) ON CONFLICT(key) DO NOTHING",
            params![format!("{PREFIX}{source}"), ROW_VALUE],
        )?;
    }
    if added > 0 {
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM settings WHERE substr(key,1,?1)=?2",
            params![PREFIX.len() as i64, PREFIX],
            |r| r.get(0),
        )?;
        if count as usize > MAX_PRIVATE_SOURCES {
            return Err(StateError::InvalidValue);
        }
    }
    Ok((added, removed))
}

fn bump_web_apps(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "UPDATE clients SET policy_revision=policy_revision+1 WHERE substr(id,1,?1)=?2",
        params![WEB_CLIENT_ID_PREFIX.len() as i64, WEB_CLIENT_ID_PREFIX],
    )?;
    Ok(())
}

impl StateStore {
    /// The private list shared by every web app (bounded, fail-closed).
    pub fn private_sources(&self) -> Result<BTreeSet<String>> {
        load_private_sources(&self.read_connection()?)
    }

    /// How many private chats still exist: forgotten ones are not counted.
    pub fn visible_private_source_count(&self) -> Result<usize> {
        let mut db = self.read_connection()?;
        let tx = db.transaction()?;
        let mut count = 0usize;
        for source in load_private_sources(&tx)? {
            if !source_is_redacted(&tx, &source)? {
                count += 1;
            }
        }
        Ok(count)
    }

    /// Trusted unlocked owner code only. Returns how many chats changed.
    pub fn set_private_sources(&self, add: &[String], remove: &[String]) -> Result<usize> {
        valid_list(add)?;
        valid_list(remove)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (added, removed) = apply(&tx, add, remove)?;
        if added + removed > 0 {
            bump_web_apps(&tx)?;
            // Hiding a chat takes access away, so it counts as a revocation.
            let policy = bump_policy(&tx, added > 0)?;
            let event = if added > 0 {
                "capability_revoked"
            } else {
                "capability_granted"
            };
            audit(&tx, None, event, Some(ClientCapability::Read), policy)?;
        }
        tx.commit()?;
        Ok(added + removed)
    }

    /// Trusted unlocked owner code only: the owner finished the sharing step
    /// for one web app. The private-list changes chosen in that step and the
    /// confirmation commit together, or not at all.
    pub fn confirm_web_sharing(
        &self,
        client_id: &str,
        add: &[String],
        remove: &[String],
    ) -> Result<()> {
        valid_id(client_id)?;
        valid_list(add)?;
        valid_list(remove)?;
        if !client_id.starts_with(WEB_CLIENT_ID_PREFIX) {
            return Err(StateError::InvalidValue);
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state: Option<String> = tx
            .query_row("SELECT state FROM clients WHERE id=?1", [client_id], |r| {
                r.get(0)
            })
            .optional()?;
        if !matches!(state.as_deref(), Some("enabled" | "disabled")) {
            return Err(StateError::InvalidValue);
        }
        apply(&tx, add, remove)?;
        // A list that cannot be read must never be confirmed over.
        load_private_sources(&tx)?;
        tx.execute(
            "INSERT INTO client_capabilities(client_id,capability,revoked_at)
             VALUES (?1,?2,NULL) ON CONFLICT(client_id,capability)
             DO UPDATE SET revoked_at=NULL,granted_at=unixepoch()",
            params![client_id, CONFIRMED],
        )?;
        bump_web_apps(&tx)?;
        let policy = bump_policy(&tx, !add.is_empty())?;
        audit(
            &tx,
            Some(client_id),
            "capability_granted",
            Some(ClientCapability::Read),
            policy,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Whether the owner finished the sharing step for this app.
    pub fn web_sharing_confirmed(&self, client_id: &str) -> Result<bool> {
        valid_id(client_id)?;
        sharing_confirmed(&self.read_connection()?, client_id)
    }
}
