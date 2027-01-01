//! Generated-contract Axum server implementation for `/healthz` and `/_test/*`.
//!
//! Implements every trait generated in `crate::control_api::axum::utilamockcontrol` by
//! `@martynovs/typespec-rust-api` so the `TypeSpec` contract in `testapi/*.tsp` directly drives
//! the live HTTP router.

use std::sync::Arc;

use axum::http::request::Parts;
use axum::Router;
use serde::de::DeserializeOwned;
use serde::Serialize;
use uuid::Uuid;

use crate::api::control::{
    apply_seed, MutateBalanceRequest, SeedRequest, SetExternalBalancesRequest, TransitionRequest,
};
use crate::api::{ApiErr, ControlErr};
use crate::config::ConfigPatch;
use crate::control_api::axum::utilamockcontrol::{
    self, assets_create, balances_mutate, config_get, config_update,
    external_counterparties_get_balances, external_counterparties_set_balances,
    external_counterparties_transfer, faults_clear_all, faults_create, faults_list, faults_remove,
    health_check, lifecycle_info, lifecycle_reset, lifecycle_seed, networks_create,
    transactions_control_transition, utxos_create, webhooks_create, webhooks_list,
    webhooks_list_deliveries, webhooks_remove, webhooks_replay_delivery, AssetsCreate,
    BalancesMutate, ConfigGet, ConfigUpdate, ExternalCounterpartiesGetBalances,
    ExternalCounterpartiesSetBalances, ExternalCounterpartiesTransfer, FaultsClearAll,
    FaultsCreate, FaultsList, FaultsRemove, HealthCheck, LifecycleInfo, LifecycleReset,
    LifecycleSeed, NetworksCreate, TransactionsControlTransition, UtxosCreate, WebhooksCreate,
    WebhooksList, WebhooksListDeliveries, WebhooksRemove, WebhooksReplayDelivery,
};
use crate::control_api::types as wire;
use crate::db::catalog::{AssetRecord, NetworkRecord};
use crate::db::UtxoRow;
use crate::engine::ledger::{mutate_external_balance, mutate_wallet_balance};
use crate::engine::transactions::{ExternalTransferRequest, TransitionGuard};
use crate::engine::Engine;
use crate::faults::CreateFaultRequest;
use crate::webhooks::{CreateWebhookRequest, ReplayError, WebhookDeliveryStatus};

/// Mount the TypeSpec-generated `/healthz` and `/_test/*` router backed by `engine`.
pub fn mount_control_router(engine: Engine) -> Router {
    let api = ControlServer(Arc::new(engine));
    utilamockcontrol::mount(Router::new(), &api)
}

struct ControlServer(Arc<Engine>);

fn wire_req<A: Serialize, B: DeserializeOwned>(value: &A) -> Result<B, ControlErr> {
    let json_val =
        serde_json::to_value(value).map_err(|e| ApiErr::invalid_argument(e.to_string()))?;
    serde_json::from_value(json_val).map_err(|e| ApiErr::invalid_argument(e.to_string()).into())
}

fn wire_resp<A: Serialize, B: DeserializeOwned>(value: &A) -> Result<B, ControlErr> {
    let json_val = serde_json::to_value(value).map_err(|e| ApiErr::internal(e.to_string()))?;
    serde_json::from_value(json_val).map_err(|e| ApiErr::internal(e.to_string()).into())
}

fn parse_optional_bool(name: &str, raw: Option<&str>) -> Result<bool, ControlErr> {
    match raw {
        None => Ok(false),
        Some(v) if v.eq_ignore_ascii_case("true") || v == "1" => Ok(true),
        Some(v) if v.eq_ignore_ascii_case("false") || v == "0" => Ok(false),
        Some(other) => Err(ApiErr::invalid_argument(format!(
            "invalid boolean query parameter `{name}`: `{other}`"
        ))
        .into()),
    }
}

impl HealthCheck for ControlServer {
    fn health_check_handler(&self) -> Option<health_check::Call> {
        Some(health_check::call_with_state(
            self.0.clone(),
            |_engine: Arc<Engine>, _parts: Parts, _input: health_check::Input| async {
                Ok(wire::HealthResponse {
                    status: "ok".into(),
                })
            },
        ))
    }
}

impl LifecycleInfo for ControlServer {
    fn lifecycle_info_handler(&self) -> Option<lifecycle_info::Call> {
        Some(lifecycle_info::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, _input: lifecycle_info::Input| async move {
                let cfg = engine.global_config();
                Ok(wire::ServerInfo {
                    version: crate::version().into(),
                    db_backend: wire_resp(&engine.store.backend())?,
                    tx_mode: wire_resp(&cfg.tx_mode)?,
                    strict_auth: engine.auth.strict,
                    webhook_public_key_pem: engine.webhooks.public_key_pem().into(),
                })
            },
        ))
    }
}

impl LifecycleReset for ControlServer {
    fn lifecycle_reset_handler(&self) -> Option<lifecycle_reset::Call> {
        Some(lifecycle_reset::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: lifecycle_reset::Input| async move {
                let reseed = parse_optional_bool("reseed", input.reseed.as_deref())?;
                engine.reset(reseed).await?;
                Ok(wire::ResetResponse {
                    reset: true,
                    reseeded: reseed,
                })
            },
        ))
    }
}

impl LifecycleSeed for ControlServer {
    fn lifecycle_seed_handler(&self) -> Option<lifecycle_seed::Call> {
        Some(lifecycle_seed::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: lifecycle_seed::Input| async move {
                let req: SeedRequest = wire_req(&input.body)?;
                let resp = apply_seed(&engine, &req).await?;
                wire_resp(&resp)
            },
        ))
    }
}

impl ConfigGet for ControlServer {
    fn config_get_handler(&self) -> Option<config_get::Call> {
        Some(config_get::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: config_get::Input| async move {
                let cfg = match input.vault_id.as_deref() {
                    Some(vid) => engine.effective_config(vid).await?,
                    None => engine.global_config(),
                };
                wire_resp(&cfg)
            },
        ))
    }
}

impl ConfigUpdate for ControlServer {
    fn config_update_handler(&self) -> Option<config_update::Call> {
        Some(config_update::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: config_update::Input| async move {
                let patch: ConfigPatch = wire_req(&input.body)?;
                let cfg = engine.patch_config(&patch).await?;
                wire_resp(&cfg)
            },
        ))
    }
}

impl BalancesMutate for ControlServer {
    fn balances_mutate_handler(&self) -> Option<balances_mutate::Call> {
        Some(balances_mutate::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: balances_mutate::Input| async move {
                let req: MutateBalanceRequest = wire_req(&input.body)?;
                let row = mutate_wallet_balance(
                    &engine.store,
                    req.mode,
                    &req.vault_id,
                    &req.wallet_id,
                    req.address_id.as_deref().unwrap_or(""),
                    &req.asset,
                    &req.amount,
                    req.frozen.as_deref(),
                )
                .await?;
                Ok(wire::BalanceRecord {
                    vault_id: row.vault_id.to_string(),
                    wallet_id: row.wallet_id.to_string(),
                    address_id: (!row.address_id.is_empty()).then(|| row.address_id.to_string()),
                    asset: row.asset_id.resource_name(),
                    amount: row.amount,
                    frozen: row.frozen,
                })
            },
        ))
    }
}

impl UtxosCreate for ControlServer {
    fn utxos_create_handler(&self) -> Option<utxos_create::Call> {
        Some(utxos_create::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: utxos_create::Input| async move {
                let req = input.body;
                engine
                    .store
                    .insert_utxo(&UtxoRow {
                        id: Uuid::new_v4().simple().to_string(),
                        vault_id: req.vault_id.as_str().into(),
                        wallet_id: req.wallet_id.as_str().into(),
                        address_id: req.address_id.as_str().into(),
                        network: req.network.clone(),
                        tx_hash: req.tx_hash.clone(),
                        vout: req.vout,
                        value: req.value.clone(),
                        state: "AVAILABLE".into(),
                        script_type: req.script_type.clone(),
                        confirmations: req.confirmations.unwrap_or(6),
                        created_at: engine.clock.now_utc(),
                    })
                    .await?;
                Ok(req)
            },
        ))
    }
}

impl AssetsCreate for ControlServer {
    fn assets_create_handler(&self) -> Option<assets_create::Call> {
        Some(assets_create::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: assets_create::Input| async move {
                let asset: AssetRecord = wire_req(&input.body)?;
                engine.store.upsert_asset(&asset).await?;
                Ok(input.body)
            },
        ))
    }
}

impl NetworksCreate for ControlServer {
    fn networks_create_handler(&self) -> Option<networks_create::Call> {
        Some(networks_create::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: networks_create::Input| async move {
                let net: NetworkRecord = wire_req(&input.body)?;
                engine.store.upsert_network(&net).await?;
                Ok(input.body)
            },
        ))
    }
}

impl TransactionsControlTransition for ControlServer {
    fn transactions_control_transition_handler(
        &self,
    ) -> Option<transactions_control_transition::Call> {
        Some(transactions_control_transition::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: transactions_control_transition::Input| async move {
                let req: TransitionRequest = wire_req(&input.body)?;
                let (prev_state, next) = engine
                    .transition_transaction_guarded(
                        &input.vault_id,
                        &input.transaction_id,
                        req.state,
                        TransitionGuard::Any,
                        req.hash,
                        req.block_number,
                        req.error,
                    )
                    .await?;
                Ok(wire::TransitionTransactionResponse {
                    name: format!(
                        "vaults/{}/transactions/{}",
                        input.vault_id, input.transaction_id
                    ),
                    previous_state: wire_resp(&prev_state)?,
                    state: wire_resp(&next.state)?,
                    hash: next.tx_hash,
                    block_number: next.block_number,
                })
            },
        ))
    }
}

impl ExternalCounterpartiesTransfer for ControlServer {
    fn external_counterparties_transfer_handler(
        &self,
    ) -> Option<external_counterparties_transfer::Call> {
        Some(external_counterparties_transfer::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: external_counterparties_transfer::Input| async move {
                let req: ExternalTransferRequest = wire_req(&input.body)?;
                let resp = engine.external_transfer(&req).await?;
                wire_resp(&resp)
            },
        ))
    }
}

async fn external_balances_response(
    engine: &Engine,
    address: String,
) -> Result<wire::ExternalAddressBalances, ControlErr> {
    let rows = engine.store.list_external_balances(&address).await?;
    let balances = rows
        .into_iter()
        .map(|r| wire::AssetAmount {
            asset: r.asset_id.resource_name(),
            amount: r.amount,
            frozen: Some(r.frozen),
        })
        .collect();
    Ok(wire::ExternalAddressBalances { address, balances })
}

impl ExternalCounterpartiesGetBalances for ControlServer {
    fn external_counterparties_get_balances_handler(
        &self,
    ) -> Option<external_counterparties_get_balances::Call> {
        Some(external_counterparties_get_balances::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>,
             _parts: Parts,
             input: external_counterparties_get_balances::Input| async move {
                external_balances_response(&engine, input.address).await
            },
        ))
    }
}

impl ExternalCounterpartiesSetBalances for ControlServer {
    fn external_counterparties_set_balances_handler(
        &self,
    ) -> Option<external_counterparties_set_balances::Call> {
        Some(external_counterparties_set_balances::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>,
             _parts: Parts,
             input: external_counterparties_set_balances::Input| async move {
                let req: SetExternalBalancesRequest = wire_req(&input.body)?;
                for b in &req.balances {
                    let _ = mutate_external_balance(
                        &engine.store,
                        &input.address,
                        &b.asset,
                        req.mode,
                        &b.amount,
                        b.frozen.as_deref(),
                    )
                    .await?;
                }
                external_balances_response(&engine, input.address).await
            },
        ))
    }
}

impl WebhooksCreate for ControlServer {
    fn webhooks_create_handler(&self) -> Option<webhooks_create::Call> {
        Some(webhooks_create::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: webhooks_create::Input| async move {
                let req: CreateWebhookRequest = wire_req(&input.body)?;
                let created = engine.webhooks.add_target(req, &engine.clock).await;
                wire_resp(&created)
            },
        ))
    }
}

impl WebhooksList for ControlServer {
    fn webhooks_list_handler(&self) -> Option<webhooks_list::Call> {
        Some(webhooks_list::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, _input: webhooks_list::Input| async move {
                let webhooks = wire_resp(&engine.webhooks.list_targets())?;
                Ok(wire::Anon2 { webhooks })
            },
        ))
    }
}

impl WebhooksRemove for ControlServer {
    fn webhooks_remove_handler(&self) -> Option<webhooks_remove::Call> {
        Some(webhooks_remove::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: webhooks_remove::Input| async move {
                if engine.webhooks.remove_target(&input.id).await {
                    Ok(())
                } else {
                    Err(ApiErr::not_found(format!("webhook `{}`", input.id)).into())
                }
            },
        ))
    }
}

impl WebhooksListDeliveries for ControlServer {
    fn webhooks_list_deliveries_handler(&self) -> Option<webhooks_list_deliveries::Call> {
        Some(webhooks_list_deliveries::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: webhooks_list_deliveries::Input| async move {
                let status: Option<WebhookDeliveryStatus> = match input.status.as_deref() {
                    Some(s) => Some(
                        serde_json::from_value(serde_json::Value::String(s.into()))
                            .map_err(|e| ApiErr::invalid_argument(e.to_string()))?,
                    ),
                    None => None,
                };
                let deliveries = engine.webhooks.list_deliveries(
                    input.vault_id.as_deref(),
                    input.event_type.as_deref(),
                    input.resource.as_deref(),
                    status,
                );
                Ok(wire::Anon3 {
                    deliveries: wire_resp(&deliveries)?,
                })
            },
        ))
    }
}

impl WebhooksReplayDelivery for ControlServer {
    fn webhooks_replay_delivery_handler(&self) -> Option<webhooks_replay_delivery::Call> {
        Some(webhooks_replay_delivery::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: webhooks_replay_delivery::Input| async move {
                let delivery = engine
                    .webhooks
                    .replay(&input.id, &engine.clock)
                    .await
                    .map_err(|e| -> ControlErr {
                        match e {
                            ReplayError::NotFound => {
                                ApiErr::not_found(format!("webhook delivery `{}`", input.id)).into()
                            }
                            ReplayError::NoTarget => ApiErr::failed_precondition(format!(
                                "webhook delivery `{}` has no target URL to replay",
                                input.id
                            ))
                            .into(),
                        }
                    })?;
                wire_resp(&delivery)
            },
        ))
    }
}

impl FaultsCreate for ControlServer {
    fn faults_create_handler(&self) -> Option<faults_create::Call> {
        Some(faults_create::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: faults_create::Input| async move {
                let req: CreateFaultRequest = wire_req(&input.body)?;
                let rule = engine.faults.add(req, &engine.clock).await;
                wire_resp(&rule)
            },
        ))
    }
}

impl FaultsList for ControlServer {
    fn faults_list_handler(&self) -> Option<faults_list::Call> {
        Some(faults_list::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, _input: faults_list::Input| async move {
                let faults = wire_resp(&engine.faults.list())?;
                Ok(wire::Anon4 { faults })
            },
        ))
    }
}

impl FaultsClearAll for ControlServer {
    fn faults_clear_all_handler(&self) -> Option<faults_clear_all::Call> {
        Some(faults_clear_all::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, _input: faults_clear_all::Input| async move {
                engine.faults.clear().await;
                Ok(())
            },
        ))
    }
}

impl FaultsRemove for ControlServer {
    fn faults_remove_handler(&self) -> Option<faults_remove::Call> {
        Some(faults_remove::call_with_state(
            self.0.clone(),
            |engine: Arc<Engine>, _parts: Parts, input: faults_remove::Input| async move {
                if engine.faults.remove(&input.id).await {
                    Ok(())
                } else {
                    Err(ApiErr::not_found(format!("fault rule `{}`", input.id)).into())
                }
            },
        ))
    }
}
