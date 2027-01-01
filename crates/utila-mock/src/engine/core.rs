//! Core stateful simulation engine coordinating storage, config, faults, and webhooks.

use std::sync::{Arc, RwLock};

use anyhow::Result;

use crate::api::control::SeedRequest;
use crate::auth::AuthConfig;
use crate::config::{Clock, ConfigPatch, RuntimeConfig};
use crate::db::Store;
use crate::faults::FaultRegistry;
use crate::webhooks::WebhookDispatcher;

/// Central application state shared by `/v2/*`, `/_test/*`, and `TestServer`.
#[derive(Clone)]
pub struct Engine {
    pub store: Store,
    pub initial_config: RuntimeConfig,
    pub global_config: Arc<RwLock<RuntimeConfig>>,
    pub startup_seed: Arc<RwLock<Option<SeedRequest>>>,
    pub faults: FaultRegistry,
    pub webhooks: WebhookDispatcher,
    pub clock: Arc<dyn Clock>,
    pub auth: AuthConfig,
}

impl Engine {
    /// Create a fluent [`crate::engine::EngineBuilder`] backed by `store` and `webhooks`.
    pub fn builder(store: Store, webhooks: WebhookDispatcher) -> crate::engine::EngineBuilder {
        crate::engine::EngineBuilder::new(store, webhooks)
    }

    /// Save the startup seed fixture so `POST /_test/reset?reseed=true` re-applies it.
    pub fn set_startup_seed(&self, seed: SeedRequest) {
        *self
            .startup_seed
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(seed);
    }

    /// Return a clone of the startup seed fixture, if any.
    pub fn startup_seed(&self) -> Option<SeedRequest> {
        self.startup_seed
            .read()
            .map_or_else(|e| e.into_inner().clone(), |g| g.clone())
    }

    /// Wipe storage, restore initial config, clear faults/webhooks, and optionally re-apply startup seed.
    pub async fn reset(&self, reseed: bool) -> Result<()> {
        self.store.reset(reseed).await?;
        self.restore_initial_config();
        self.faults.clear().await;
        self.webhooks.clear();
        if reseed {
            if let Some(seed) = self.startup_seed() {
                let _ = crate::api::control::apply_seed(self, &seed)
                    .await
                    .map_err(|e| anyhow::anyhow!("reseed failed: {}", e.message))?;
            }
        }
        Ok(())
    }

    /// Restore `global_config` to `initial_config`.
    pub fn restore_initial_config(&self) {
        *self
            .global_config
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = self.initial_config.clone();
    }

    /// Return the global config snapshot.
    pub fn global_config(&self) -> RuntimeConfig {
        self.global_config
            .read()
            .map_or_else(|e| e.into_inner().clone(), |g| g.clone())
    }

    /// Resolve effective config for `vault_id` (per-vault override if present, else global).
    pub async fn effective_config(&self, vault_id: &str) -> Result<RuntimeConfig> {
        if let Some(mut cfg) = self.store.get_vault_config(vault_id).await? {
            cfg.vault_id = Some(vault_id.into());
            return Ok(cfg);
        }
        Ok(self.global_config())
    }

    /// Apply a [`ConfigPatch`] globally or for a specific vault.
    pub async fn patch_config(&self, patch: &ConfigPatch) -> Result<RuntimeConfig> {
        if let Some(vault_id) = &patch.vault_id {
            let mut cfg = self.effective_config(vault_id).await?;
            cfg.vault_id = Some(vault_id.clone());
            cfg.apply_patch(patch);
            self.store.put_vault_config(vault_id, &cfg).await?;
            return Ok(cfg);
        }
        let updated = {
            let mut guard = self
                .global_config
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.apply_patch(patch);
            guard.clone()
        };
        Ok(updated)
    }

    /// Seed vaults, wallets, addresses, balances, external balances, and webhooks.
    pub async fn seed(&self, req: &SeedRequest) -> Result<crate::api::control::SeedResponse> {
        crate::api::control::apply_seed(self, req)
            .await
            .map_err(|e| anyhow::anyhow!("seed failed: {}", e.message))
    }
}
