//! CLI arguments, runtime configuration, and injectable clock for `utila-mock`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use clap::{Parser, ValueEnum};
use serde::{Deserialize, Serialize};
use utilars::wire::V2TransactionStateEnum;
use utilars::{AssetId, VaultId};

/// Default JWT audience matching real Utila API v2.
pub const DEFAULT_JWT_AUDIENCE: &str = "https://api.utila.io/";

/// Log output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    #[default]
    Pretty,
    Json,
}

/// Transaction lifecycle progression mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TxMode {
    #[default]
    Auto,
    Manual,
}

/// Active storage backend kind reported by `GET /_test/info`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbBackend {
    Memory,
    Sqlite,
    Postgres,
}

impl DbBackend {
    /// Classify a database URL into its backend kind.
    pub fn from_url(url: &str) -> Self {
        if url.starts_with("postgres://") || url.starts_with("postgresql://") {
            Self::Postgres
        } else if url == "sqlite::memory:"
            || url.contains(":memory:")
            || url.contains("mode=memory")
        {
            Self::Memory
        } else {
            Self::Sqlite
        }
    }
}

/// AML screening action matching `testapi/common.tsp` and Utila `v2AMLActionEnum`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AmlAction {
    #[default]
    Deny,
    Allow,
    Alert,
}

/// Asset + decimal display-unit amount pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetAmount {
    pub asset: AssetId,
    pub amount: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen: Option<String>,
}

/// AML screening rule configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AmlRules {
    #[serde(default)]
    pub blocked_addresses: Vec<String>,
    #[serde(default)]
    pub action: AmlAction,
}

/// Global or per-vault runtime behavior configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_id: Option<VaultId>,
    pub tx_mode: TxMode,
    pub tx_delay_ms: u64,
    pub pause_at_state: V2TransactionStateEnum,
    pub no_balance_check: bool,
    pub approval_quorum: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_decline_above: Option<AssetAmount>,
    pub aml_rules: AmlRules,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            vault_id: None,
            tx_mode: TxMode::Auto,
            tx_delay_ms: 0,
            pause_at_state: V2TransactionStateEnum::AwaitingApproval,
            no_balance_check: false,
            approval_quorum: 1,
            auto_decline_above: None,
            aml_rules: AmlRules::default(),
        }
    }
}

/// Three-state JSON patch field: omitted (`Unchanged`), explicit `null` (`Clear`), or a value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PatchField<T> {
    #[default]
    Unchanged,
    Clear,
    Set(T),
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for PatchField<T> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Ok(match Option::<T>::deserialize(deserializer)? {
            Some(v) => Self::Set(v),
            None => Self::Clear,
        })
    }
}

impl<T: Serialize> Serialize for PatchField<T> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Unchanged | Self::Clear => serializer.serialize_none(),
            Self::Set(v) => v.serialize(serializer),
        }
    }
}

impl<T> PatchField<T> {
    const fn is_unchanged(&self) -> bool {
        matches!(self, Self::Unchanged)
    }
}

/// Partial update applied via `PATCH /_test/config`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ConfigPatch {
    #[serde(default)]
    pub vault_id: Option<VaultId>,
    #[serde(default)]
    pub tx_mode: Option<TxMode>,
    #[serde(default)]
    pub tx_delay_ms: Option<u64>,
    #[serde(default)]
    pub pause_at_state: Option<V2TransactionStateEnum>,
    #[serde(default)]
    pub no_balance_check: Option<bool>,
    #[serde(default)]
    pub approval_quorum: Option<u32>,
    #[serde(default, skip_serializing_if = "PatchField::is_unchanged")]
    pub auto_decline_above: PatchField<AssetAmount>,
    #[serde(default)]
    pub aml_rules: Option<AmlRules>,
}

impl RuntimeConfig {
    /// Merge a [`ConfigPatch`] into this config in place.
    pub fn apply_patch(&mut self, patch: &ConfigPatch) {
        if let Some(mode) = patch.tx_mode {
            self.tx_mode = mode;
        }
        if let Some(delay) = patch.tx_delay_ms {
            self.tx_delay_ms = delay;
        }
        if let Some(state) = patch.pause_at_state {
            self.pause_at_state = state;
        }
        if let Some(no_check) = patch.no_balance_check {
            self.no_balance_check = no_check;
        }
        if let Some(quorum) = patch.approval_quorum {
            self.approval_quorum = quorum;
        }
        match &patch.auto_decline_above {
            PatchField::Unchanged => {}
            PatchField::Clear => self.auto_decline_above = None,
            PatchField::Set(v) => self.auto_decline_above = Some(v.clone()),
        }
        if let Some(aml) = &patch.aml_rules {
            self.aml_rules = aml.clone();
        }
    }
}

/// CLI flags and environment variables for `utila-mock`.
#[derive(Debug, Clone, Parser)]
#[command(name = "utila-mock", version, about = "Utila v2 API test server")]
pub struct Cli {
    /// Address to bind the HTTP server to.
    #[arg(long, env = "HOST", default_value = "127.0.0.1")]
    pub host: String,

    /// Port to listen on.
    #[arg(long, env = "PORT", default_value_t = 8080)]
    pub port: u16,

    /// Database connection URL (`sqlite::memory:`, `sqlite://...`, or `postgres://...`).
    #[arg(long, env = "DATABASE_URL", default_value = "sqlite::memory:")]
    pub db: String,

    /// Default transaction lifecycle mode (`auto` or `manual`).
    #[arg(long, env = "TX_MODE", value_enum, default_value_t = TxMode::Auto)]
    pub mode: TxMode,

    /// Delay in milliseconds between automatic transaction state transitions.
    #[arg(long, env = "TX_DELAY_MS", default_value_t = 0)]
    pub tx_delay_ms: u64,

    /// Skip available-balance checks on transfer initiation.
    #[arg(long, env = "NO_BALANCE_CHECK", default_value_t = false)]
    pub no_balance_check: bool,

    /// Path to a YAML or JSON fixture file applied on startup.
    #[arg(long, env = "SEED_FILE")]
    pub seed: Option<PathBuf>,

    /// Default webhook target URL registered at startup.
    #[arg(long, env = "WEBHOOK_URL")]
    pub webhook_url: Option<String>,

    /// Optional PEM-encoded RSA-4096 private key for deterministic webhook signing.
    #[arg(long, env = "WEBHOOK_KEY_PEM")]
    pub webhook_key_pem: Option<String>,

    /// Require valid RS256 JWT authentication on `/v2/*` endpoints.
    #[arg(long, env = "STRICT_AUTH", default_value_t = false)]
    pub strict_auth: bool,

    /// PEM-encoded RSA public key used to verify JWTs when `--strict-auth` is enabled.
    #[arg(long, env = "PUBLIC_KEY_PEM")]
    pub public_key_pem: Option<String>,

    /// Expected JWT `aud` claim when `--strict-auth` is enabled.
    #[arg(long, env = "JWT_AUDIENCE", default_value = DEFAULT_JWT_AUDIENCE)]
    pub jwt_audience: String,

    /// Optional expected JWT `sub` claim when `--strict-auth` is enabled.
    #[arg(long, env = "JWT_SUBJECT")]
    pub jwt_subject: Option<String>,

    /// Structured log format (`pretty` or `json`).
    #[arg(long, env = "LOG_FORMAT", value_enum, default_value_t = LogFormat::Pretty)]
    pub log_format: LogFormat,

    /// Optional OpenTelemetry OTLP HTTP endpoint for span export.
    #[arg(long, env = "OTEL_EXPORTER_OTLP_ENDPOINT")]
    pub otlp_endpoint: Option<String>,
}

impl Cli {
    /// Build the initial global [`RuntimeConfig`] from CLI options.
    pub fn runtime_config(&self) -> RuntimeConfig {
        RuntimeConfig {
            tx_mode: self.mode,
            tx_delay_ms: self.tx_delay_ms,
            no_balance_check: self.no_balance_check,
            ..RuntimeConfig::default()
        }
    }
}

/// Injectable wall-clock source (keeps all timestamp and JWT expiry logic deterministic in tests).
pub trait Clock: Send + Sync {
    fn now_utc(&self) -> DateTime<Utc>;
}

/// Production clock backed by `chrono::Utc::now()`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_utc(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// Deterministic test clock that can be inspected, set, and advanced without sleeping.
#[derive(Debug, Clone)]
pub struct FakeClock {
    now: Arc<Mutex<DateTime<Utc>>>,
}

impl FakeClock {
    pub fn new(start: DateTime<Utc>) -> Self {
        Self {
            now: Arc::new(Mutex::new(start)),
        }
    }

    pub fn advance(&self, delta: Duration) {
        *self
            .now
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) += delta;
    }

    pub fn set(&self, instant: DateTime<Utc>) {
        *self
            .now
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = instant;
    }
}

impl Clock for FakeClock {
    fn now_utc(&self) -> DateTime<Utc> {
        self.now.lock().map_or_else(|e| *e.into_inner(), |g| *g)
    }
}
