//! Fluent builder for constructing an [`Engine`].

use std::sync::{Arc, RwLock};

use crate::auth::AuthConfig;
use crate::config::{Clock, RuntimeConfig, SystemClock, DEFAULT_JWT_AUDIENCE};
use crate::db::Store;
use crate::engine::Engine;
use crate::faults::FaultRegistry;
use crate::webhooks::WebhookDispatcher;

/// Fluent builder for [`Engine`] with sensible defaults for config, clock, and auth.
pub struct EngineBuilder {
    store: Store,
    webhooks: WebhookDispatcher,
    config: RuntimeConfig,
    clock: Arc<dyn Clock>,
    auth: AuthConfig,
}

impl EngineBuilder {
    /// Start building an [`Engine`] backed by `store` and `webhooks`.
    pub fn new(store: Store, webhooks: WebhookDispatcher) -> Self {
        Self {
            store,
            webhooks,
            config: RuntimeConfig::default(),
            clock: Arc::new(SystemClock),
            auth: AuthConfig {
                strict: false,
                public_key_pem: None,
                jwt_audience: DEFAULT_JWT_AUDIENCE.into(),
                jwt_subject: None,
            },
        }
    }

    /// Set the initial global [`RuntimeConfig`].
    #[must_use]
    pub fn config(mut self, config: RuntimeConfig) -> Self {
        self.config = config;
        self
    }

    /// Set the [`Clock`] implementation (defaults to [`SystemClock`]).
    #[must_use]
    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Set the [`AuthConfig`] (defaults to permissive Bearer auth).
    #[must_use]
    pub fn auth(mut self, auth: AuthConfig) -> Self {
        self.auth = auth;
        self
    }

    /// Build an in-memory [`Engine`] without hydrating persisted faults/webhooks from `store`.
    #[must_use]
    pub fn build(self) -> Engine {
        Engine {
            store: self.store,
            initial_config: self.config.clone(),
            global_config: Arc::new(RwLock::new(self.config)),
            startup_seed: Arc::new(RwLock::new(None)),
            faults: FaultRegistry::new(),
            webhooks: self.webhooks,
            clock: self.clock,
            auth: self.auth,
        }
    }

    /// Build an [`Engine`] that hydrates persisted webhooks, deliveries, and fault rules from `store`.
    pub async fn build_persisted(self) -> Engine {
        let faults = FaultRegistry::with_store(self.store.clone()).await;
        let webhooks = self.webhooks.with_store(self.store.clone()).await;
        Engine {
            store: self.store,
            initial_config: self.config.clone(),
            global_config: Arc::new(RwLock::new(self.config)),
            startup_seed: Arc::new(RwLock::new(None)),
            faults,
            webhooks,
            clock: self.clock,
            auth: self.auth,
        }
    }
}
