//! MP-ADR-018 T10: per-client rate limits with separate budgets for
//! discovery, `/authorize`, `/token` and `/mcp`, and a per-client egress
//! circuit breaker. A refusal or a tripped breaker affects that client key
//! only. Resetting a breaker is an owner action. All state is bounded and
//! driven by the injectable clock, so tests never sleep.
use std::collections::HashMap;

/// Which budget a request draws from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Budget {
    Discovery,
    Authorize,
    Token,
    Mcp,
}

/// Who a budget belongs to. Unauthenticated traffic (discovery, or an
/// unknown client id) shares one key per budget so it can never drain a
/// registered client's budget.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LimitKey {
    Anonymous,
    Client(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub max_requests: u32,
    pub window_ms: u64,
}

/// Limits for one gateway. Every value is bounded by `MAX_*` safety ceilings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub discovery: Window,
    pub authorize: Window,
    pub token: Window,
    pub mcp: Window,
    /// Response bytes one client may receive from `/mcp` per window before
    /// its breaker trips.
    pub egress_bytes: u64,
    pub egress_window_ms: u64,
}

pub const MAX_REQUESTS_PER_WINDOW: u32 = 10_000;
pub const MAX_EGRESS_BYTES: u64 = 512 * 1024 * 1024;
/// Upper bound on tracked keys; beyond it new clients share the anonymous
/// key (fail closed on memory, never open).
pub const MAX_TRACKED_KEYS: usize = 1024;

impl Default for Limits {
    fn default() -> Self {
        let minute = 60_000;
        Self {
            discovery: Window {
                max_requests: 120,
                window_ms: minute,
            },
            authorize: Window {
                max_requests: 20,
                window_ms: minute,
            },
            token: Window {
                max_requests: 30,
                window_ms: minute,
            },
            mcp: Window {
                max_requests: 240,
                window_ms: minute,
            },
            egress_bytes: 64 * 1024 * 1024,
            egress_window_ms: 10 * minute,
        }
    }
}

impl Limits {
    /// Clamp every value to the engine safety ceilings.
    pub fn bounded(mut self) -> Self {
        for window in [
            &mut self.discovery,
            &mut self.authorize,
            &mut self.token,
            &mut self.mcp,
        ] {
            window.max_requests = window.max_requests.clamp(1, MAX_REQUESTS_PER_WINDOW);
            window.window_ms = window.window_ms.clamp(1_000, 3_600_000);
        }
        self.egress_bytes = self.egress_bytes.clamp(1, MAX_EGRESS_BYTES);
        self.egress_window_ms = self.egress_window_ms.clamp(1_000, 3_600_000);
        self
    }

    fn window(&self, budget: Budget) -> Window {
        match budget {
            Budget::Discovery => self.discovery,
            Budget::Authorize => self.authorize,
            Budget::Token => self.token,
            Budget::Mcp => self.mcp,
        }
    }
}

#[derive(Clone, Copy)]
struct Counter {
    started_ms: u64,
    used: u64,
}

impl Counter {
    fn take(&mut self, now_ms: u64, window_ms: u64, amount: u64, max: u64) -> bool {
        if now_ms.saturating_sub(self.started_ms) >= window_ms {
            self.started_ms = now_ms;
            self.used = 0;
        }
        if self.used.saturating_add(amount) > max {
            return false;
        }
        self.used += amount;
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitDecision {
    Allowed,
    RateLimited,
    BreakerOpen,
}

pub(crate) struct Limiter {
    limits: Limits,
    requests: HashMap<(LimitKey, Budget), Counter>,
    egress: HashMap<LimitKey, Counter>,
    tripped: std::collections::HashSet<LimitKey>,
}

impl Limiter {
    pub(crate) fn new(limits: Limits) -> Self {
        Self {
            limits: limits.bounded(),
            requests: HashMap::new(),
            egress: HashMap::new(),
            tripped: Default::default(),
        }
    }

    fn bounded_key(&self, key: LimitKey) -> LimitKey {
        let known = self.requests.keys().any(|(k, _)| *k == key) || self.egress.contains_key(&key);
        if !known && self.requests.len() + self.egress.len() >= MAX_TRACKED_KEYS {
            LimitKey::Anonymous
        } else {
            key
        }
    }

    pub(crate) fn check(&mut self, key: LimitKey, budget: Budget, now_ms: u64) -> LimitDecision {
        let key = self.bounded_key(key);
        if self.tripped.contains(&key) {
            return LimitDecision::BreakerOpen;
        }
        let window = self.limits.window(budget);
        let counter = self.requests.entry((key, budget)).or_insert(Counter {
            started_ms: now_ms,
            used: 0,
        });
        if counter.take(now_ms, window.window_ms, 1, u64::from(window.max_requests)) {
            LimitDecision::Allowed
        } else {
            LimitDecision::RateLimited
        }
    }

    /// Records response bytes sent to `key`. Exceeding the egress budget trips
    /// that key's breaker until the owner resets it.
    pub(crate) fn record_egress(
        &mut self,
        key: LimitKey,
        bytes: u64,
        now_ms: u64,
    ) -> LimitDecision {
        let key = self.bounded_key(key);
        if self.tripped.contains(&key) {
            return LimitDecision::BreakerOpen;
        }
        let (max, window) = (self.limits.egress_bytes, self.limits.egress_window_ms);
        let counter = self.egress.entry(key.clone()).or_insert(Counter {
            started_ms: now_ms,
            used: 0,
        });
        if counter.take(now_ms, window, bytes, max) {
            LimitDecision::Allowed
        } else {
            self.tripped.insert(key);
            LimitDecision::BreakerOpen
        }
    }

    pub(crate) fn breaker_open(&self, key: &LimitKey) -> bool {
        self.tripped.contains(key)
    }

    /// Owner action.
    pub(crate) fn reset_breaker(&mut self, key: &LimitKey) -> bool {
        self.egress.remove(key);
        self.tripped.remove(key)
    }

    /// Lock/stop: forget request and egress counters. Tripped breakers stay
    /// tripped; only the owner resets them.
    pub(crate) fn clear_counters(&mut self) {
        self.requests.clear();
        self.egress.clear();
    }
}
