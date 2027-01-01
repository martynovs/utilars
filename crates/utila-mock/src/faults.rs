//! HTTP and domain fault injection registry (`testapi/faults.tsp`).

use std::sync::{Arc, RwLock};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utilars::wire::V2TransactionStateEnum;
use utilars::{AssetId, VaultId, WalletId};
use uuid::Uuid;

use crate::config::Clock;
use crate::db::catalog::bare_asset_id;

/// Optional scoping criteria for when a fault rule fires (all set fields must match).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultMatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_id: Option<VaultId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallet_id: Option<WalletId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<AssetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_types: Option<Vec<String>>,
}

/// Discriminated HTTP or domain fault action (`kind` tag).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FaultAction {
    #[serde(rename_all = "camelCase")]
    Http {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default)]
        delay_ms: u64,
    },
    #[serde(rename_all = "camelCase")]
    TxOutcome {
        state: V2TransactionStateEnum,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    TxStall {
        at_state: V2TransactionStateEnum,
    },
    #[serde(rename_all = "camelCase")]
    AuthReject {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    WebhookDrop,
    #[serde(rename_all = "camelCase")]
    WebhookDelay {
        delay_ms: u64,
    },
    #[serde(rename_all = "camelCase")]
    WebhookDuplicate {
        #[serde(default = "default_dup_count")]
        count: u32,
    },
    WebhookBadSignature,
}

const fn default_dup_count() -> u32 {
    2
}

/// Request payload for `POST /_test/faults`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateFaultRequest {
    #[serde(rename = "match")]
    pub match_rule: FaultMatch,
    pub action: FaultAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<u32>,
}

/// Stored fault rule returned by `POST`/`GET /_test/faults`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultRule {
    pub id: String,
    #[serde(rename = "match")]
    pub match_rule: FaultMatch,
    pub action: FaultAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<u32>,
    pub hits: u64,
    pub created_at: DateTime<Utc>,
}

/// Context passed when evaluating fault rules at a hook point.
#[derive(Debug, Default)]
pub struct FaultContext<'a> {
    pub method: Option<&'a str>,
    pub path: Option<&'a str>,
    pub vault_id: Option<&'a str>,
    pub wallet_id: Option<&'a str>,
    pub asset: Option<&'a str>,
    pub destination_address: Option<&'a str>,
    pub event_type: Option<&'a str>,
}

/// Thread-safe fault rule registry with atomic `remaining` hit countdown and optional SQL persistence.
#[derive(Clone, Default)]
pub struct FaultRegistry {
    rules: Arc<RwLock<Vec<FaultRule>>>,
    store: Option<crate::db::Store>,
}

impl FaultRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a registry backed by `store`, hydrating any persisted fault rules.
    pub async fn with_store(store: crate::db::Store) -> Self {
        let initial = store.list_fault_rule_rows().await.unwrap_or_default();
        Self {
            rules: Arc::new(RwLock::new(initial)),
            store: Some(store),
        }
    }

    pub async fn add(&self, req: CreateFaultRequest, clock: &Arc<dyn Clock>) -> FaultRule {
        let rule = FaultRule {
            id: Uuid::new_v4().simple().to_string(),
            match_rule: req.match_rule,
            action: req.action,
            remaining: req.remaining,
            hits: 0,
            created_at: clock.now_utc(),
        };
        self.rules
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(rule.clone());
        if let Some(store) = &self.store {
            drop(store.upsert_fault_rule(&rule).await);
        }
        rule
    }

    pub fn list(&self) -> Vec<FaultRule> {
        self.rules.read().map_or_else(|_| Vec::new(), |g| g.clone())
    }

    pub async fn clear(&self) {
        self.rules
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        if let Some(store) = &self.store {
            drop(store.clear_fault_rule_rows().await);
        }
    }

    pub async fn remove(&self, id: &str) -> bool {
        let removed = self.rules.write().is_ok_and(|mut guard| {
            let before = guard.len();
            guard.retain(|r| r.id != id);
            guard.len() < before
        });
        if removed {
            if let Some(store) = &self.store {
                drop(store.delete_fault_rule_row(id).await);
            }
        }
        removed
    }

    /// Find the first active rule matching `ctx` and `predicate`, atomically decrementing `remaining`.
    pub async fn trigger<F>(&self, ctx: &FaultContext<'_>, predicate: F) -> Option<FaultAction>
    where
        F: Fn(&FaultAction) -> bool,
    {
        let updated = {
            let mut guard = self.rules.write().ok()?;
            let mut found = None;
            for rule in guard.iter_mut() {
                if rule.remaining == Some(0) {
                    continue;
                }
                if !predicate(&rule.action) || !matches_rule(&rule.match_rule, ctx) {
                    continue;
                }
                rule.hits += 1;
                if let Some(rem) = &mut rule.remaining {
                    *rem = rem.saturating_sub(1);
                }
                found = Some(rule.clone());
                break;
            }
            found
        }?;
        if let Some(store) = &self.store {
            drop(store.upsert_fault_rule(&updated).await);
        }
        Some(updated.action)
    }
}

pub fn matches_rule(rule: &FaultMatch, ctx: &FaultContext<'_>) -> bool {
    if let Some(m) = &rule.method {
        if !ctx.method.is_some_and(|cm| cm.eq_ignore_ascii_case(m)) {
            return false;
        }
    }
    if let Some(pat) = &rule.path_pattern {
        if !ctx.path.is_some_and(|cp| glob_match(pat, cp)) {
            return false;
        }
    }
    if let Some(v) = &rule.vault_id {
        if ctx.vault_id != Some(v.as_str()) {
            return false;
        }
    }
    if let Some(w) = &rule.wallet_id {
        if ctx.wallet_id != Some(w.as_str()) {
            return false;
        }
    }
    if let Some(a) = &rule.asset {
        if ctx
            .asset
            .is_none_or(|ca| bare_asset_id(ca) != bare_asset_id(a))
        {
            return false;
        }
    }
    if let Some(dest) = &rule.destination_address {
        if !ctx
            .destination_address
            .is_some_and(|cd| cd.eq_ignore_ascii_case(dest))
        {
            return false;
        }
    }
    if let Some(events) = &rule.event_types {
        if !ctx
            .event_type
            .is_some_and(|ce| events.iter().any(|e| e == ce))
        {
            return false;
        }
    }
    true
}

/// Simple `*`-wildcard glob matcher for request path patterns.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    if !pattern.contains('*') {
        return text == pattern || text.starts_with(pattern);
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    let mut rest = text;
    for (idx, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if idx == 0 {
            let Some(after) = rest.strip_prefix(part) else {
                return false;
            };
            rest = after;
        } else if idx == parts.len() - 1 {
            return rest.ends_with(part);
        } else if let Some(pos) = rest.find(part) {
            rest = rest.get(pos + part.len()..).unwrap_or("");
        } else {
            return false;
        }
    }
    true
}
