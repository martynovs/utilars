//! Transactions `/v2/*` handlers.

use axum::body::Bytes;
use axum::extract::{Extension, Path, Query, RawQuery, State};
use axum::response::{IntoResponse as _, Response};
use axum::Json;
use serde::Deserialize;
use utilars::wire::{
    ApiV2Address, GoogleRpcStatus, TransactionAmlScreeningProviderEnum, TransactionTransfer,
    TransactionsInitiateTransactionBody, TransactionsVoteOnTransactionRequestBody,
    V2BatchGetTransactionsResponse, V2CancelTransactionResponse, V2EstimateTransactionFeeResponse,
    V2EvmFeeEstimation, V2GetLatestTransactionSimulationResponse,
    V2GetTransactionAmlScreeningResponse, V2GetTransactionResponse, V2InitiateTransactionResponse,
    V2ListTransactionsResponse, V2PublishTransactionResponse, V2ReplaceTransactionResponse,
    V2SimulateTransactionResponse, V2Transaction, V2TransactionAmlScreening,
    V2TransactionDirectionEnum, V2TransactionRequest, V2TransactionSimulation,
    V2TransactionStateEnum, V2TransactionTypeEnum, V2VoteOnTransactionRequestResponse,
};
use utilars::{SimulationId, SimulationRef, TransactionId, TransactionRef, VaultId};

use crate::api::v2::vaults::parse_repeated_param;
use crate::api::{paginate, parse_view, ApiErr, ResourceView, ViewQuery};
use crate::auth::AuthPrincipal;
use crate::db::TransactionRow;
use crate::engine::transactions::TransitionGuard;
use crate::engine::Engine;
use crate::filter;
use crate::filter_eval::{eval_transaction, validate_transaction, TxFilterRow};

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListTxQuery {
    pub page_size: Option<usize>,
    pub page_token: Option<String>,
    pub skip: Option<usize>,
    pub filter: Option<String>,
    pub order_by: Option<String>,
    pub view: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetNoteBody {
    pub note: Option<String>,
}

pub async fn list_transactions(
    State(engine): State<Engine>,
    Path(vault_id): Path<VaultId>,
    Query(q): Query<ListTxQuery>,
) -> Result<Json<V2ListTransactionsResponse>, ApiErr> {
    let parsed_filter = q
        .filter
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(filter::parse)
        .transpose()?;
    if let Some(expr) = &parsed_filter {
        validate_transaction(expr)?;
    }
    let mut rows = engine.store.list_transactions(&vault_id).await?;
    if let Some(expr) = &parsed_filter {
        let mut kept = Vec::with_capacity(rows.len());
        for row in rows {
            let view = TxFilterRow::from(&row);
            if eval_transaction(expr, &view)? {
                kept.push(row);
            }
        }
        rows = kept;
    }
    if let Some(order) = &q.order_by {
        let lower = order.to_ascii_lowercase();
        if !lower.contains("desc") {
            rows.sort_by_key(|a| a.created_at);
        }
    }
    let view = parse_view(q.view.as_deref())?;
    let (page, next) = paginate(rows, q.page_size, q.page_token.as_deref(), q.skip);
    Ok(Json(V2ListTransactionsResponse {
        transactions: page.iter().map(|r| to_v2_transaction(r, view)).collect(),
        next_page_token: next,
        ..V2ListTransactionsResponse::default()
    }))
}

pub async fn initiate_transaction(
    State(engine): State<Engine>,
    Path(vault_id): Path<VaultId>,
    Extension(principal): Extension<AuthPrincipal>,
    Json(body): Json<TransactionsInitiateTransactionBody>,
) -> Result<Json<V2InitiateTransactionResponse>, ApiErr> {
    let row = engine
        .initiate_transaction(
            &vault_id,
            body.request_id.as_deref(),
            &body,
            &principal.subject,
        )
        .await?;
    let tx = to_v2_transaction(&row, ResourceView::Full);
    Ok(Json(V2InitiateTransactionResponse {
        transaction: Some(tx),
        ..V2InitiateTransactionResponse::default()
    }))
}

pub async fn get_transaction(
    State(engine): State<Engine>,
    Path((vault_id, tx_id)): Path<(VaultId, TransactionId)>,
    Query(vq): Query<ViewQuery>,
) -> Result<Json<V2GetTransactionResponse>, ApiErr> {
    let view = parse_view(vq.view.as_deref())?;
    let row = engine
        .store
        .get_transaction(&vault_id, &tx_id)
        .await?
        .ok_or_else(|| ApiErr::not_found(format!("transaction `{tx_id}`")))?;
    Ok(Json(V2GetTransactionResponse {
        transaction: Some(to_v2_transaction(&row, view)),
        ..V2GetTransactionResponse::default()
    }))
}

pub async fn batch_get_transactions(
    State(engine): State<Engine>,
    Path(vault_id): Path<VaultId>,
    RawQuery(raw): RawQuery,
) -> Result<Json<V2BatchGetTransactionsResponse>, ApiErr> {
    let view_param = parse_repeated_param(raw.as_deref(), "view");
    let view = parse_view(view_param.first().map(String::as_str))?;
    let names = parse_repeated_param(raw.as_deref(), "names");
    let mut transactions = Vec::new();
    for name in names {
        let tid = name.rsplit('/').next().unwrap_or(&name);
        if let Some(row) = engine.store.get_transaction(&vault_id, tid).await? {
            transactions.push(to_v2_transaction(&row, view));
        }
    }
    Ok(Json(V2BatchGetTransactionsResponse {
        transactions,
        ..V2BatchGetTransactionsResponse::default()
    }))
}

pub async fn estimate_fee(
    State(_engine): State<Engine>,
    Path(_vault_id): Path<VaultId>,
    _body: Bytes,
) -> Json<V2EstimateTransactionFeeResponse> {
    Json(V2EstimateTransactionFeeResponse {
        total_fee: Some("420000000000000".into()),
        evm_fee: Some(V2EvmFeeEstimation {
            gas_price: Some("20000000000".into()),
            gas_used: Some("21000".into()),
        }),
        ..V2EstimateTransactionFeeResponse::default()
    })
}

pub async fn simulate_transaction(
    State(engine): State<Engine>,
    Path(vault_id): Path<VaultId>,
    _body: Bytes,
) -> Json<V2SimulateTransactionResponse> {
    Json(V2SimulateTransactionResponse {
        transaction_simulation: Some(V2TransactionSimulation {
            name: Some(format!(
                "vaults/{vault_id}/transactionSimulations/sim-latest"
            )),
            simulation_time: Some(engine.clock.now_utc()),
            ..V2TransactionSimulation::default()
        }),
        ..V2SimulateTransactionResponse::default()
    })
}

pub async fn get_aml_screening(
    State(engine): State<Engine>,
    Path((vault_id, tx_id)): Path<(VaultId, TransactionId)>,
) -> Result<Json<V2GetTransactionAmlScreeningResponse>, ApiErr> {
    if engine
        .store
        .get_transaction(&vault_id, &tx_id)
        .await?
        .is_none()
    {
        return Err(ApiErr::not_found(format!("transaction `{tx_id}`")));
    }
    Ok(Json(V2GetTransactionAmlScreeningResponse {
        aml_screening: Some(V2TransactionAmlScreening {
            provider: Some(TransactionAmlScreeningProviderEnum::Chainalysis),
            raw_responses: Vec::new(),
        }),
    }))
}

pub async fn get_latest_simulation(
    State(engine): State<Engine>,
    Path((vault_id, tx_id)): Path<(VaultId, TransactionId)>,
) -> Result<Json<V2GetLatestTransactionSimulationResponse>, ApiErr> {
    if engine
        .store
        .get_transaction(&vault_id, &tx_id)
        .await?
        .is_none()
    {
        return Err(ApiErr::not_found(format!("transaction `{tx_id}`")));
    }
    Ok(Json(V2GetLatestTransactionSimulationResponse {
        transaction_simulation: Some(V2TransactionSimulation {
            name: Some(SimulationRef::resource_name(
                &vault_id,
                &SimulationId::new(&tx_id),
            )),
            simulation_time: Some(engine.clock.now_utc()),
            ..V2TransactionSimulation::default()
        }),
        ..V2GetLatestTransactionSimulationResponse::default()
    }))
}

/// Dispatch `POST /v2/vaults/{vaultId}/transactions/{txId}:{action}` (`cancel`, `publish`, `replace`, `setNote`).
pub async fn tx_post_action(
    State(engine): State<Engine>,
    Path((vault_id, tx_action)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, ApiErr> {
    let Some((tx_id, action)) = tx_action.split_once(':') else {
        return Err(ApiErr::not_found(format!(
            "unknown transaction endpoint `{tx_action}`"
        )));
    };
    match action {
        "cancel" => {
            let _ = engine
                .transition_transaction_guarded(
                    &vault_id,
                    tx_id,
                    V2TransactionStateEnum::Canceled,
                    TransitionGuard::NonTerminal,
                    None,
                    None,
                    Some("canceled by caller".into()),
                )
                .await?;
            Ok(Json(V2CancelTransactionResponse(serde_json::Map::new())).into_response())
        }
        "publish" => {
            let (_, row) = engine
                .transition_transaction_guarded(
                    &vault_id,
                    tx_id,
                    V2TransactionStateEnum::Published,
                    TransitionGuard::NonTerminal,
                    None,
                    None,
                    None,
                )
                .await?;
            Ok(Json(V2PublishTransactionResponse {
                transaction: Some(to_v2_transaction(&row, ResourceView::Full)),
            })
            .into_response())
        }
        "replace" => {
            let req: SetNoteBody = serde_json::from_slice(&body).unwrap_or_default();
            let replacement = engine
                .replace_transaction(&vault_id, tx_id, req.note)
                .await?;
            Ok(Json(V2ReplaceTransactionResponse {
                transaction: Some(to_v2_transaction(&replacement, ResourceView::Full)),
                ..V2ReplaceTransactionResponse::default()
            })
            .into_response())
        }
        "setNote" => {
            let req: SetNoteBody = serde_json::from_slice(&body).unwrap_or_default();
            let now = engine.clock.now_utc();
            if !engine
                .store
                .update_transaction_note(&vault_id, tx_id, req.note.as_deref(), now)
                .await?
            {
                return Err(ApiErr::not_found(format!("transaction `{tx_id}`")));
            }
            let row = engine
                .store
                .get_transaction(&vault_id, tx_id)
                .await?
                .ok_or_else(|| ApiErr::not_found(format!("transaction `{tx_id}`")))?;
            Ok(Json(V2PublishTransactionResponse {
                transaction: Some(to_v2_transaction(&row, ResourceView::Full)),
            })
            .into_response())
        }
        _ => Err(ApiErr::unimplemented(&format!(
            "/v2/vaults/{vault_id}/transactions/{tx_id}:{action}"
        ))),
    }
}

/// Dispatch `POST /v2/vaults/{vaultId}/transactionRequests/{reqId}:vote`.
pub async fn tx_request_post_action(
    State(engine): State<Engine>,
    Path((vault_id, req_action)): Path<(String, String)>,
    Extension(principal): Extension<AuthPrincipal>,
    body: Bytes,
) -> Result<Json<V2VoteOnTransactionRequestResponse>, ApiErr> {
    let Some((tx_id, action)) = req_action.split_once(':') else {
        return Err(ApiErr::not_found(format!(
            "unknown transactionRequest endpoint `{req_action}`"
        )));
    };
    if action != "vote" {
        return Err(ApiErr::unimplemented(&format!(
            "/v2/vaults/{vault_id}/transactionRequests/{tx_id}:{action}"
        )));
    }
    let req: TransactionsVoteOnTransactionRequestBody = serde_json::from_slice(&body)
        .map_err(|e| ApiErr::invalid_argument(format!("invalid vote body: {e}")))?;
    let row = engine
        .vote_transaction(&vault_id, tx_id, &principal.subject, req.vote)
        .await?;
    let state = serde_json::from_value(serde_json::Value::String(row.state))
        .unwrap_or(V2TransactionStateEnum::AwaitingApproval);
    Ok(Json(V2VoteOnTransactionRequestResponse {
        transaction_state: Some(state),
    }))
}

fn to_v2_transaction(row: &TransactionRow, view: ResourceView) -> V2Transaction {
    let transfers = match view {
        ResourceView::Basic => Vec::new(),
        ResourceView::Full => row
            .destinations
            .iter()
            .map(|(dest, amt)| TransactionTransfer {
                amount: Some(amt.clone()),
                asset: row.asset_id.as_ref().map(utilars::AssetId::resource_name),
                source_address: row.from_address.as_ref().map(|a| ApiV2Address {
                    value: Some(a.clone()),
                    ..ApiV2Address::default()
                }),
                destination_address: Some(ApiV2Address {
                    value: Some(dest.clone()),
                    ..ApiV2Address::default()
                }),
                ..TransactionTransfer::default()
            })
            .collect(),
    };
    let state = serde_json::from_value(serde_json::Value::String(row.state.clone())).ok();
    let sub_type = serde_json::from_value(serde_json::Value::String(row.sub_type.clone())).ok();
    let direction = serde_json::from_value(serde_json::Value::String(row.direction.clone()))
        .unwrap_or(V2TransactionDirectionEnum::Outgoing);
    V2Transaction {
        name: Some(TransactionRef::resource_name(&row.vault_id, &row.id)),
        state,
        type_: Some(V2TransactionTypeEnum::Transaction),
        sub_type,
        direction: Some(direction),
        create_time: Some(row.created_at),
        spam: Some(row.spam),
        transfers,
        request: Some(V2TransactionRequest {
            name: Some(format!(
                "vaults/{}/transactionRequests/{}",
                row.vault_id, row.id
            )),
            external_id: row.external_id.clone(),
            source_wallet: row.from_wallet.clone(),
            sponsor_wallet: row.sponsor.clone(),
            ..V2TransactionRequest::default()
        }),
        network: row.network.clone(),
        hash: row.tx_hash.clone(),
        block_number: row.block_number.clone(),
        note: row.note.clone(),
        error: row.error_message.as_ref().map(|msg| GoogleRpcStatus {
            message: Some(msg.clone()),
            ..GoogleRpcStatus::default()
        }),
        ..V2Transaction::default()
    }
}
