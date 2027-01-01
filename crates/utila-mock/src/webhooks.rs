//! RSA-4096 SHA-512 PSS webhook signing, delivery log, replay, and webhook fault injection.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context as _, Result};
use base64::Engine as _;
use chrono::{DateTime, Utc};
use rand::rngs::OsRng;
use rsa::pkcs8::{DecodePrivateKey as _, EncodePublicKey as _, LineEnding};
use rsa::pss::BlindedSigningKey;
use rsa::signature::{RandomizedSigner as _, SignatureEncoding as _};
use rsa::RsaPrivateKey;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha512;
use utilars::VaultId;
use uuid::Uuid;

use crate::config::Clock;
use crate::faults::{FaultAction, FaultContext, FaultRegistry};

/// Delivery status matching `testapi/common.tsp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WebhookDeliveryStatus {
    Delivered,
    Failed,
    Dropped,
    Recorded,
}

/// Errors returned by [`WebhookDispatcher::replay`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayError {
    NotFound,
    NoTarget,
}

/// Request payload for `POST /_test/webhooks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateWebhookRequest {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_id: Option<VaultId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_types: Option<Vec<String>>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

const fn default_enabled() -> bool {
    true
}

/// Registered webhook target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookTarget {
    pub id: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_id: Option<VaultId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_types: Option<Vec<String>>,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
}

/// Recorded webhook delivery returned by `GET /_test/webhooks/deliveries`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookDelivery {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub vault_id: VaultId,
    pub event_type: String,
    pub resource: String,
    pub status: WebhookDeliveryStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    pub attempts: u32,
    pub signature_header: String,
    pub payload: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_at: Option<DateTime<Utc>>,
}

/// RSA-4096 webhook signer + persistent delivery log + HTTP dispatcher.
#[derive(Clone)]
pub struct WebhookDispatcher {
    signing_key: Arc<RsaPrivateKey>,
    public_key_pem: String,
    http: reqwest::Client,
    targets: Arc<RwLock<Vec<WebhookTarget>>>,
    deliveries: Arc<RwLock<Vec<WebhookDelivery>>>,
    store: Option<crate::db::Store>,
}

impl WebhookDispatcher {
    /// Build a dispatcher from an optional PEM-encoded RSA private key (generating a fresh
    /// RSA-4096 key if `pem` is `None`).
    pub fn new(pem: Option<&str>) -> Result<Self> {
        let priv_key = if let Some(pem) = pem {
            RsaPrivateKey::from_pkcs8_pem(pem).context("parse webhook private key PEM")?
        } else {
            RsaPrivateKey::new(&mut OsRng, 4096).context("generate RSA-4096 webhook key")?
        };
        let public_key_pem = priv_key
            .to_public_key()
            .to_public_key_pem(LineEnding::LF)
            .context("encode webhook public key PEM")?;
        Ok(Self {
            signing_key: Arc::new(priv_key),
            public_key_pem,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()?,
            targets: Arc::new(RwLock::new(Vec::new())),
            deliveries: Arc::new(RwLock::new(Vec::new())),
            store: None,
        })
    }

    /// Attach a [`Store`], hydrating any persisted targets and deliveries.
    pub async fn with_store(mut self, store: crate::db::Store) -> Self {
        let targets = store.list_webhook_rows().await.unwrap_or_default();
        let deliveries = store.list_webhook_delivery_rows().await.unwrap_or_default();
        self.targets = Arc::new(RwLock::new(targets));
        self.deliveries = Arc::new(RwLock::new(deliveries));
        self.store = Some(store);
        self
    }

    /// Public key PEM exposed by `GET /_test/info` and verified by `utilars::webhook::WebhookKey::from_pem`.
    pub fn public_key_pem(&self) -> &str {
        &self.public_key_pem
    }

    /// Sign `raw_body` using RSA-PSS SHA-512 and return standard base64 (`X-Utila-Signature`).
    pub fn sign(&self, raw_body: &[u8]) -> String {
        let signer = BlindedSigningKey::<Sha512>::new((*self.signing_key).clone());
        let sig = signer.sign_with_rng(&mut OsRng, raw_body);
        base64::engine::general_purpose::STANDARD.encode(sig.to_bytes())
    }

    pub async fn add_target(
        &self,
        req: CreateWebhookRequest,
        clock: &Arc<dyn Clock>,
    ) -> WebhookTarget {
        let target = WebhookTarget {
            id: Uuid::new_v4().simple().to_string(),
            url: req.url,
            vault_id: req.vault_id,
            event_types: req.event_types,
            enabled: req.enabled,
            created_at: clock.now_utc(),
        };
        self.targets
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(target.clone());
        if let Some(store) = &self.store {
            drop(store.upsert_webhook(&target).await);
        }
        target
    }

    pub fn list_targets(&self) -> Vec<WebhookTarget> {
        self.targets
            .read()
            .map_or_else(|_| Vec::new(), |g| g.clone())
    }

    pub async fn remove_target(&self, id: &str) -> bool {
        let removed = self.targets.write().is_ok_and(|mut g| {
            let before = g.len();
            g.retain(|t| t.id != id);
            g.len() < before
        });
        if removed {
            if let Some(store) = &self.store {
                drop(store.delete_webhook_row(id).await);
            }
        }
        removed
    }

    pub fn clear(&self) {
        self.targets
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.deliveries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    pub fn list_deliveries(
        &self,
        vault_id: Option<&str>,
        event_type: Option<&str>,
        resource: Option<&str>,
        status: Option<WebhookDeliveryStatus>,
    ) -> Vec<WebhookDelivery> {
        self.deliveries.read().map_or_else(
            |_| Vec::new(),
            |g| {
                g.iter()
                    .filter(|d| vault_id.is_none_or(|v| d.vault_id == v))
                    .filter(|d| event_type.is_none_or(|e| d.event_type == e))
                    .filter(|d| resource.is_none_or(|r| d.resource == r))
                    .filter(|d| status.is_none_or(|s| d.status == s))
                    .cloned()
                    .collect()
            },
        )
    }

    /// Build a Utila-compatible JSON event envelope, sign it, record it, and POST to matching targets.
    #[expect(
        clippy::too_many_arguments,
        reason = "explicit webhook envelope fields"
    )]
    pub async fn emit(
        &self,
        vault_id: &str,
        event_type: &str,
        resource_type: &str,
        resource: &str,
        details: Option<Value>,
        faults: &FaultRegistry,
        clock: &Arc<dyn Clock>,
    ) -> Vec<WebhookDelivery> {
        let payload = build_envelope(vault_id, event_type, resource_type, resource, details);
        let raw = serde_json::to_vec(&payload).unwrap_or_default();
        let mut sig = self.sign(&raw);

        let fctx = FaultContext {
            vault_id: Some(vault_id),
            event_type: Some(event_type),
            ..FaultContext::default()
        };
        let fault = faults
            .trigger(&fctx, |a| {
                matches!(
                    a,
                    FaultAction::WebhookDrop
                        | FaultAction::WebhookDelay { .. }
                        | FaultAction::WebhookDuplicate { .. }
                        | FaultAction::WebhookBadSignature
                )
            })
            .await;

        let meta = EventMeta {
            vault_id,
            event_type,
            resource,
        };
        let matching = self.matching_targets(vault_id, event_type);
        let mut dup_count = 1_u32;
        match fault {
            Some(FaultAction::WebhookDrop) => {
                if matching.is_empty() {
                    let rec = make_local_delivery(
                        None,
                        meta,
                        WebhookDeliveryStatus::Dropped,
                        sig,
                        payload,
                        Some("dropped by fault rule".into()),
                        clock,
                    );
                    self.push_delivery(rec.clone()).await;
                    return vec![rec];
                }
                let mut dropped = Vec::with_capacity(matching.len());
                for target in matching {
                    let rec = make_local_delivery(
                        Some((target.id, target.url)),
                        meta,
                        WebhookDeliveryStatus::Dropped,
                        sig.clone(),
                        payload.clone(),
                        Some("dropped by fault rule".into()),
                        clock,
                    );
                    self.push_delivery(rec.clone()).await;
                    dropped.push(rec);
                }
                return dropped;
            }
            Some(FaultAction::WebhookDelay { delay_ms }) => {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            Some(FaultAction::WebhookDuplicate { count }) => {
                dup_count = count.max(1);
            }
            Some(FaultAction::WebhookBadSignature) => {
                sig = base64::engine::general_purpose::STANDARD.encode(b"corrupted-signature");
            }
            _ => {}
        }

        if matching.is_empty() {
            let rec = make_local_delivery(
                None,
                meta,
                WebhookDeliveryStatus::Recorded,
                sig,
                payload,
                None,
                clock,
            );
            self.push_delivery(rec.clone()).await;
            return vec![rec];
        }

        let mut results = Vec::new();
        for target in matching {
            for _ in 0..dup_count {
                let rec = self
                    .send_to_target(&target, meta, &raw, &payload, &sig, clock)
                    .await;
                self.push_delivery(rec.clone()).await;
                results.push(rec);
            }
        }
        results
    }

    fn matching_targets(&self, vault_id: &str, event_type: &str) -> Vec<WebhookTarget> {
        self.list_targets()
            .into_iter()
            .filter(|t| t.enabled)
            .filter(|t| t.vault_id.as_deref().is_none_or(|v| v == vault_id))
            .filter(|t| {
                t.event_types
                    .as_ref()
                    .is_none_or(|evs| evs.iter().any(|e| e == event_type))
            })
            .collect()
    }

    /// Re-deliver an existing recorded webhook by delivery id.
    pub async fn replay(
        &self,
        delivery_id: &str,
        clock: &Arc<dyn Clock>,
    ) -> Result<WebhookDelivery, ReplayError> {
        let orig = self
            .deliveries
            .read()
            .ok()
            .and_then(|g| g.iter().find(|d| d.id == delivery_id).cloned())
            .ok_or(ReplayError::NotFound)?;
        let url = orig.url.clone().ok_or(ReplayError::NoTarget)?;
        let raw = serde_json::to_vec(&orig.payload).unwrap_or_default();
        let (status, http_status, error, delivered_at) = self
            .post_signed(&url, &orig.signature_header, raw, clock)
            .await;
        let mut updated = orig;
        updated.status = status;
        updated.http_status = http_status;
        updated.attempts += 1;
        updated.error = error;
        updated.delivered_at = delivered_at;
        if let Ok(mut g) = self.deliveries.write() {
            if let Some(slot) = g.iter_mut().find(|d| d.id == delivery_id) {
                *slot = updated.clone();
            }
        }
        if let Some(store) = &self.store {
            drop(store.upsert_webhook_delivery(&updated).await);
        }
        Ok(updated)
    }

    async fn post_signed(
        &self,
        url: &str,
        sig: &str,
        raw: Vec<u8>,
        clock: &Arc<dyn Clock>,
    ) -> (
        WebhookDeliveryStatus,
        Option<u16>,
        Option<String>,
        Option<DateTime<Utc>>,
    ) {
        let res = self
            .http
            .post(url)
            .header("content-type", "application/json")
            .header("x-utila-signature", sig)
            .body(raw)
            .send()
            .await;
        let now = clock.now_utc();
        match res {
            Ok(resp) if resp.status().is_success() => (
                WebhookDeliveryStatus::Delivered,
                Some(resp.status().as_u16()),
                None,
                Some(now),
            ),
            Ok(resp) => (
                WebhookDeliveryStatus::Failed,
                Some(resp.status().as_u16()),
                Some(format!("HTTP {}", resp.status().as_u16())),
                None,
            ),
            Err(e) => (
                WebhookDeliveryStatus::Failed,
                None,
                Some(e.to_string()),
                None,
            ),
        }
    }

    async fn send_to_target(
        &self,
        target: &WebhookTarget,
        meta: EventMeta<'_>,
        raw: &[u8],
        payload: &Value,
        sig: &str,
        clock: &Arc<dyn Clock>,
    ) -> WebhookDelivery {
        let now = clock.now_utc();
        let (status, http_status, error, delivered_at) = self
            .post_signed(&target.url, sig, raw.to_vec(), clock)
            .await;
        WebhookDelivery {
            id: Uuid::new_v4().simple().to_string(),
            webhook_id: Some(target.id.clone()),
            url: Some(target.url.clone()),
            vault_id: meta.vault_id.into(),
            event_type: meta.event_type.into(),
            resource: meta.resource.into(),
            status,
            http_status,
            attempts: 1,
            signature_header: sig.into(),
            payload: payload.clone(),
            error,
            created_at: now,
            delivered_at,
        }
    }

    async fn push_delivery(&self, rec: WebhookDelivery) {
        if let Some(store) = &self.store {
            drop(store.upsert_webhook_delivery(&rec).await);
        }
        self.deliveries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(rec);
    }
}

fn build_envelope(
    vault_id: &str,
    event_type: &str,
    resource_type: &str,
    resource: &str,
    details: Option<Value>,
) -> Value {
    let mut payload = json!({
        "id": Uuid::new_v4().simple().to_string(),
        "vault": utilars::VaultId::new(vault_id).resource_name(),
        "type": event_type,
        "resourceType": resource_type,
        "resource": resource,
    });
    if let (Some(det), Some(obj)) = (details, payload.as_object_mut()) {
        obj.insert("details".into(), det);
    }
    payload
}

#[derive(Debug, Clone, Copy)]
struct EventMeta<'a> {
    vault_id: &'a str,
    event_type: &'a str,
    resource: &'a str,
}

fn make_local_delivery(
    target: Option<(String, String)>,
    meta: EventMeta<'_>,
    status: WebhookDeliveryStatus,
    signature_header: String,
    payload: Value,
    error: Option<String>,
    clock: &Arc<dyn Clock>,
) -> WebhookDelivery {
    let (webhook_id, url) = target.map_or((None, None), |(id, u)| (Some(id), Some(u)));
    WebhookDelivery {
        id: Uuid::new_v4().simple().to_string(),
        webhook_id,
        url,
        vault_id: meta.vault_id.into(),
        event_type: meta.event_type.into(),
        resource: meta.resource.into(),
        status,
        http_status: None,
        attempts: 0,
        signature_header,
        payload,
        error,
        created_at: clock.now_utc(),
        delivered_at: None,
    }
}
