//! Wallets & Addresses `/v2/*` handlers.

use axum::extract::{Path, Query, RawQuery, State};
use axum::response::{IntoResponse as _, Response};
use axum::Json;
use serde::Deserialize;
use utilars::wire::{
    V2BatchGetWalletAddressesResponse, V2BatchGetWalletsResponse, V2CreateWalletAddressResponse,
    V2CreateWalletResponse, V2GetWalletAddressResponse, V2GetWalletResponse,
    V2ListWalletAddressesResponse, V2ListWalletsResponse, V2Wallet, V2WalletAddress,
};
use utilars::{AddressId, NetworkId, VaultId, WalletAddressRef, WalletId, WalletRef};
use uuid::Uuid;

use crate::api::v2::balances;
use crate::api::v2::vaults::parse_repeated_param;
use crate::api::{paginate, parse_view, ApiErr, ResourceView, ViewQuery};
use crate::db::address::generate_address;
use crate::db::catalog::bare_network_id;
use crate::db::{WalletAddressRow, WalletRow};
use crate::engine::Engine;
use crate::filter;
use crate::filter_eval::{eval_address, eval_wallet, validate_address, validate_wallet};

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListWalletsQuery {
    pub page_size: Option<usize>,
    pub page_token: Option<String>,
    pub skip: Option<usize>,
    pub filter: Option<String>,
    pub order_by: Option<String>,
    #[serde(default)]
    pub show_archived: bool,
    pub view: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListAddressesQuery {
    pub page_size: Option<usize>,
    pub page_token: Option<String>,
    pub skip: Option<usize>,
    pub filter: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateWalletBody {
    pub display_name: String,
    #[serde(default)]
    pub external: Option<bool>,
    #[serde(default)]
    pub networks: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAddressBody {
    pub network: String,
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveWalletBody {
    #[serde(default)]
    pub allow_missing: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchNamesBody {
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default)]
    pub allow_missing: bool,
}

#[derive(Debug, Default, serde::Serialize)]
pub struct EmptyResponse {}

pub async fn list_wallets(
    State(engine): State<Engine>,
    Path(vault_id): Path<VaultId>,
    Query(q): Query<ListWalletsQuery>,
) -> Result<Json<V2ListWalletsResponse>, ApiErr> {
    let parsed_filter = q
        .filter
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(filter::parse)
        .transpose()?;
    if let Some(expr) = &parsed_filter {
        validate_wallet(expr)?;
    }
    let mut rows = engine.store.list_wallets(&vault_id).await?;
    if !q.show_archived {
        rows.retain(|w| !w.archived);
    }
    if let Some(expr) = &parsed_filter {
        let mut kept = Vec::with_capacity(rows.len());
        for w in rows {
            if eval_wallet(expr, &w)? {
                kept.push(w);
            }
        }
        rows = kept;
    }
    if let Some(order) = &q.order_by {
        if order.contains("create_time") || order.contains("createTime") {
            rows.sort_by_key(|a| a.created_at);
        } else if order.contains("display_name") || order.contains("displayName") {
            rows.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        }
        if order.to_ascii_lowercase().contains("desc") {
            rows.reverse();
        }
    }
    let view = parse_view(q.view.as_deref())?;
    let (page, next) = paginate(rows, q.page_size, q.page_token.as_deref(), q.skip);
    Ok(Json(V2ListWalletsResponse {
        wallets: page.iter().map(|w| to_v2_wallet(w, view)).collect(),
        next_page_token: next,
        ..V2ListWalletsResponse::default()
    }))
}

/// Specification for seeding/generating a single wallet address.
#[derive(Debug, Clone)]
pub struct AddressSeedSpec {
    pub network: String,
    pub address: Option<String>,
    pub display_name: Option<String>,
}

/// Persist deterministic (or explicit) addresses for a wallet.
pub async fn upsert_wallet_addresses(
    engine: &Engine,
    vault_id: &str,
    wallet_id: &str,
    specs: &[AddressSeedSpec],
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<WalletAddressRow>, ApiErr> {
    let mut rows = Vec::with_capacity(specs.len());
    for (idx, spec) in specs.iter().enumerate() {
        let net_id = bare_network_id(&spec.network);
        let (family, testnet) = engine
            .store
            .get_network(net_id)
            .await?
            .map_or(("EVM".into(), false), |n| (n.family, n.testnet));
        let aid = format!("addr-{idx}");
        let addr_val = spec.address.clone().unwrap_or_else(|| {
            generate_address(
                &family,
                testnet,
                &format!("{vault_id}:{wallet_id}:{net_id}:{idx}"),
            )
        });
        let row = WalletAddressRow {
            vault_id: vault_id.into(),
            wallet_id: wallet_id.into(),
            id: aid.into(),
            network: NetworkId::new(net_id).resource_name(),
            address: addr_val,
            display_name: spec.display_name.clone().unwrap_or_default(),
            created_at: now,
        };
        engine.store.upsert_address(&row).await?;
        rows.push(row);
    }
    Ok(rows)
}

pub async fn create_wallet(
    State(engine): State<Engine>,
    Path(vault_id): Path<VaultId>,
    Json(body): Json<CreateWalletBody>,
) -> Result<Json<V2CreateWalletResponse>, ApiErr> {
    if engine.store.get_vault(&vault_id).await?.is_none() {
        return Err(ApiErr::not_found(format!("vault `{vault_id}`")));
    }
    let id = WalletId::new(Uuid::new_v4().simple().to_string());
    let now = engine.clock.now_utc();
    let row = WalletRow {
        vault_id: vault_id.clone(),
        id: id.clone(),
        display_name: body.display_name,
        external: body.external.unwrap_or(false),
        archived: false,
        networks: body.networks.clone(),
        created_at: now,
    };
    engine.store.upsert_wallet(&row).await?;

    let specs: Vec<AddressSeedSpec> = body
        .networks
        .iter()
        .map(|n| AddressSeedSpec {
            network: n.clone(),
            address: None,
            display_name: None,
        })
        .collect();
    let _ = upsert_wallet_addresses(&engine, &vault_id, &id, &specs, now).await?;

    engine
        .webhooks
        .emit(
            &vault_id,
            "WALLET_CREATED",
            "WALLET",
            &WalletRef::resource_name(&vault_id, &id),
            None,
            &engine.faults,
            &engine.clock,
        )
        .await;

    Ok(Json(V2CreateWalletResponse {
        wallet: Some(to_v2_wallet(&row, ResourceView::Full)),
    }))
}

pub async fn get_wallet(
    State(engine): State<Engine>,
    Path((vault_id, wallet_id)): Path<(VaultId, WalletId)>,
    Query(vq): Query<ViewQuery>,
) -> Result<Json<V2GetWalletResponse>, ApiErr> {
    if wallet_id.contains(':') {
        return Err(ApiErr::unimplemented(&format!(
            "/v2/vaults/{vault_id}/wallets/{wallet_id}"
        )));
    }
    let view = parse_view(vq.view.as_deref())?;
    let w = engine
        .store
        .get_wallet(&vault_id, &wallet_id)
        .await?
        .ok_or_else(|| ApiErr::not_found(format!("wallet `{wallet_id}`")))?;
    Ok(Json(V2GetWalletResponse {
        wallet: Some(to_v2_wallet(&w, view)),
    }))
}

pub async fn batch_get_wallets(
    State(engine): State<Engine>,
    Path(vault_id): Path<VaultId>,
    RawQuery(raw): RawQuery,
) -> Result<Json<V2BatchGetWalletsResponse>, ApiErr> {
    let view_param = parse_repeated_param(raw.as_deref(), "view");
    let view = parse_view(view_param.first().map(String::as_str))?;
    let names = parse_repeated_param(raw.as_deref(), "names");
    let mut wallets = Vec::new();
    for name in names {
        let wid = name.rsplit('/').next().unwrap_or(&name);
        if let Some(w) = engine.store.get_wallet(&vault_id, wid).await? {
            wallets.push(to_v2_wallet(&w, view));
        }
    }
    Ok(Json(V2BatchGetWalletsResponse { wallets }))
}

pub async fn batch_archive_wallets(
    State(engine): State<Engine>,
    Path(vault_id): Path<VaultId>,
    Json(body): Json<BatchNamesBody>,
) -> Result<Json<EmptyResponse>, ApiErr> {
    batch_set_wallets_archived(&engine, &vault_id, &body, true).await
}

pub async fn batch_unarchive_wallets(
    State(engine): State<Engine>,
    Path(vault_id): Path<VaultId>,
    Json(body): Json<BatchNamesBody>,
) -> Result<Json<EmptyResponse>, ApiErr> {
    batch_set_wallets_archived(&engine, &vault_id, &body, false).await
}

async fn batch_set_wallets_archived(
    engine: &Engine,
    vault_id: &str,
    body: &BatchNamesBody,
    archived: bool,
) -> Result<Json<EmptyResponse>, ApiErr> {
    for name in &body.names {
        let wid = name.rsplit('/').next().unwrap_or(name);
        let updated = engine
            .store
            .set_wallet_archived(vault_id, wid, archived)
            .await?;
        if !updated && !body.allow_missing {
            return Err(ApiErr::not_found(format!("wallet `{wid}`")));
        }
    }
    Ok(Json(EmptyResponse {}))
}

/// Dispatch `POST /v2/vaults/{vaultId}/wallets/{walletId}:{action}`.
pub async fn wallet_post_action(
    State(engine): State<Engine>,
    Path((vault_id, wallet_action)): Path<(String, String)>,
    body: axum::body::Bytes,
) -> Result<Response, ApiErr> {
    let Some((wallet_id, action)) = wallet_action.split_once(':') else {
        return Err(ApiErr::not_found(format!(
            "unknown wallet endpoint `{wallet_action}`"
        )));
    };
    match action {
        "archive" | "unarchive" => {
            let archived = action == "archive";
            let req: ArchiveWalletBody = serde_json::from_slice(&body).unwrap_or_default();
            let updated = engine
                .store
                .set_wallet_archived(&vault_id, wallet_id, archived)
                .await?;
            if !updated && !req.allow_missing {
                return Err(ApiErr::not_found(format!("wallet `{wallet_id}`")));
            }
            let w = engine.store.get_wallet(&vault_id, wallet_id).await?;
            Ok(Json(V2GetWalletResponse {
                wallet: w.as_ref().map(|row| to_v2_wallet(row, ResourceView::Full)),
            })
            .into_response())
        }
        "queryBalances" => {
            let resp =
                balances::query_wallet_balances(&engine, &vault_id, wallet_id, &body).await?;
            Ok(resp.into_response())
        }
        "queryUTXOs" => {
            let resp = balances::query_wallet_utxos(&engine, &vault_id, wallet_id, &body).await?;
            Ok(resp.into_response())
        }
        _ => Err(ApiErr::unimplemented(&format!(
            "/v2/vaults/{vault_id}/wallets/{wallet_id}:{action}"
        ))),
    }
}

pub async fn list_addresses(
    State(engine): State<Engine>,
    Path((vault_id, wallet_id)): Path<(VaultId, WalletId)>,
    Query(q): Query<ListAddressesQuery>,
) -> Result<Json<V2ListWalletAddressesResponse>, ApiErr> {
    let parsed_filter = q
        .filter
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(filter::parse)
        .transpose()?;
    if let Some(expr) = &parsed_filter {
        validate_address(expr)?;
    }
    let mut rows = engine.store.list_addresses(&vault_id, &wallet_id).await?;
    if let Some(expr) = &parsed_filter {
        let mut kept = Vec::with_capacity(rows.len());
        for a in rows {
            if eval_address(expr, &a)? {
                kept.push(a);
            }
        }
        rows = kept;
    }
    let (page, next) = paginate(rows, q.page_size, q.page_token.as_deref(), q.skip);
    Ok(Json(V2ListWalletAddressesResponse {
        wallet_addresses: page.iter().map(to_v2_address).collect(),
        next_page_token: next,
        ..V2ListWalletAddressesResponse::default()
    }))
}

pub async fn create_address(
    State(engine): State<Engine>,
    Path((vault_id, wallet_id)): Path<(VaultId, WalletId)>,
    Json(body): Json<CreateAddressBody>,
) -> Result<Json<V2CreateWalletAddressResponse>, ApiErr> {
    if engine
        .store
        .get_wallet(&vault_id, &wallet_id)
        .await?
        .is_none()
    {
        return Err(ApiErr::not_found(format!("wallet `{wallet_id}`")));
    }
    let net_id = bare_network_id(&body.network);
    let (family, testnet) = engine
        .store
        .get_network(net_id)
        .await?
        .map_or(("EVM".into(), false), |n| (n.family, n.testnet));
    let existing = engine.store.list_addresses(&vault_id, &wallet_id).await?;
    let id = AddressId::new(Uuid::new_v4().simple().to_string());
    let addr = generate_address(
        &family,
        testnet,
        &format!("{vault_id}:{wallet_id}:{net_id}:{}", existing.len()),
    );
    let row = WalletAddressRow {
        vault_id: vault_id.clone(),
        wallet_id: wallet_id.clone(),
        id: id.clone(),
        network: NetworkId::new(net_id).resource_name(),
        address: addr,
        display_name: body.display_name.unwrap_or_default(),
        created_at: engine.clock.now_utc(),
    };
    engine.store.upsert_address(&row).await?;

    engine
        .webhooks
        .emit(
            &vault_id,
            "WALLET_ADDRESS_CREATED",
            "WALLET_ADDRESS",
            &WalletAddressRef::resource_name(&vault_id, &wallet_id, &id),
            None,
            &engine.faults,
            &engine.clock,
        )
        .await;

    Ok(Json(V2CreateWalletAddressResponse {
        wallet_address: Some(to_v2_address(&row)),
    }))
}

pub async fn get_address(
    State(engine): State<Engine>,
    Path((vault_id, wallet_id, address_id)): Path<(VaultId, WalletId, AddressId)>,
) -> Result<Json<V2GetWalletAddressResponse>, ApiErr> {
    let a = engine
        .store
        .get_address(&vault_id, &wallet_id, &address_id)
        .await?
        .ok_or_else(|| ApiErr::not_found(format!("address `{address_id}`")))?;
    Ok(Json(V2GetWalletAddressResponse {
        wallet_address: Some(to_v2_address(&a)),
    }))
}

pub async fn batch_get_addresses(
    State(engine): State<Engine>,
    Path((vault_id, wallet_id)): Path<(VaultId, WalletId)>,
    RawQuery(raw): RawQuery,
) -> Result<Json<V2BatchGetWalletAddressesResponse>, ApiErr> {
    let names = parse_repeated_param(raw.as_deref(), "names");
    let mut out = Vec::new();
    for name in names {
        let aid = name.rsplit('/').next().unwrap_or(&name);
        if let Some(a) = engine.store.get_address(&vault_id, &wallet_id, aid).await? {
            out.push(to_v2_address(&a));
        }
    }
    Ok(Json(V2BatchGetWalletAddressesResponse {
        wallet_addresses: out,
    }))
}

fn to_v2_wallet(w: &WalletRow, view: ResourceView) -> V2Wallet {
    V2Wallet {
        name: Some(WalletRef::resource_name(&w.vault_id, &w.id)),
        display_name: w.display_name.clone(),
        external: Some(w.external),
        archived: Some(w.archived),
        networks: match view {
            ResourceView::Basic => Vec::new(),
            ResourceView::Full => w.networks.clone(),
        },
        create_time: Some(w.created_at),
        btc_details: None,
        converted_value: None,
        create_params: None,
        creator: None,
        evm_details: None,
        has_frozen_assets: None,
        incomplete_value: None,
        labels: Vec::new(),
        solana_details: None,
        stellar_details: None,
        ton_details: None,
        tron_details: None,
        xrpl_details: None,
    }
}

fn to_v2_address(a: &WalletAddressRow) -> V2WalletAddress {
    V2WalletAddress {
        name: Some(format!(
            "vaults/{}/wallets/{}/addresses/{}",
            a.vault_id, a.wallet_id, a.id
        )),
        address: Some(a.address.clone()),
        network: a.network.clone(),
        display_name: Some(a.display_name.clone()),
        create_params: None,
        format: None,
        key: None,
        key_derivation_path: Vec::new(),
        note: None,
        type_: None,
    }
}
