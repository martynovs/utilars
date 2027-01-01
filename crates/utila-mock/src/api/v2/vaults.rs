//! Vaults, Assets, and Networks `/v2/*` handlers.

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use utilars::wire::{
    NetworkCaipDetails, V2Asset, V2BatchContract, V2BatchGetAssetsResponse, V2GetAssetResponse,
    V2GetNetworkResponse, V2GetVaultAssetResponse, V2GetVaultResponse, V2ListNetworksResponse,
    V2ListVaultNetworksResponse, V2ListVaultsResponse, V2Network, V2NetworkStatusEnum, V2Vault,
};
use utilars::{AssetId, NetworkId, VaultId};

use crate::api::{paginate, ApiErr};
use crate::db::catalog::{AssetRecord, NetworkRecord};
use crate::db::VaultRow;
use crate::engine::Engine;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageParams {
    pub page_size: Option<usize>,
    pub page_token: Option<String>,
    pub skip: Option<usize>,
}

pub async fn list_vaults(
    State(engine): State<Engine>,
    Query(q): Query<PageParams>,
) -> Result<Json<V2ListVaultsResponse>, ApiErr> {
    let all = engine.store.list_vaults().await?;
    let (page, next) = paginate(all, q.page_size, q.page_token.as_deref(), q.skip);
    Ok(Json(V2ListVaultsResponse {
        vaults: page.iter().map(to_v2_vault).collect(),
        next_page_token: next,
        ..V2ListVaultsResponse::default()
    }))
}

pub async fn get_vault(
    State(engine): State<Engine>,
    Path(vault_id): Path<VaultId>,
) -> Result<Json<V2GetVaultResponse>, ApiErr> {
    let v = engine
        .store
        .get_vault(&vault_id)
        .await?
        .ok_or_else(|| ApiErr::not_found(format!("vault `{vault_id}`")))?;
    Ok(Json(V2GetVaultResponse {
        vault: Some(to_v2_vault(&v)),
    }))
}

pub async fn batch_get_assets(
    State(engine): State<Engine>,
    axum::extract::RawQuery(raw): axum::extract::RawQuery,
) -> Result<Json<V2BatchGetAssetsResponse>, ApiErr> {
    let names = parse_repeated_param(raw.as_deref(), "names");
    let mut assets = Vec::new();
    for name in names {
        if let Some(a) = engine.store.get_asset(&name).await? {
            assets.push(to_v2_asset(&a));
        }
    }
    Ok(Json(V2BatchGetAssetsResponse { assets }))
}

pub async fn get_asset(
    State(engine): State<Engine>,
    Path(asset_id): Path<AssetId>,
) -> Result<Json<V2GetAssetResponse>, ApiErr> {
    let a = engine
        .store
        .get_asset(&asset_id)
        .await?
        .ok_or_else(|| ApiErr::not_found(format!("asset `{asset_id}`")))?;
    Ok(Json(V2GetAssetResponse {
        asset: Some(to_v2_asset(&a)),
    }))
}

pub async fn get_vault_asset(
    State(engine): State<Engine>,
    Path((vault_id, asset_id)): Path<(VaultId, AssetId)>,
) -> Result<Json<V2GetVaultAssetResponse>, ApiErr> {
    if engine.store.get_vault(&vault_id).await?.is_none() {
        return Err(ApiErr::not_found(format!("vault `{vault_id}`")));
    }
    let a = engine
        .store
        .get_asset(&asset_id)
        .await?
        .ok_or_else(|| ApiErr::not_found(format!("asset `{asset_id}`")))?;
    Ok(Json(V2GetVaultAssetResponse {
        asset: Some(to_v2_asset(&a)),
    }))
}

pub async fn list_networks(
    State(engine): State<Engine>,
    Query(q): Query<PageParams>,
) -> Result<Json<V2ListNetworksResponse>, ApiErr> {
    let all = engine.store.list_networks().await?;
    let (page, next) = paginate(all, q.page_size, q.page_token.as_deref(), q.skip);
    Ok(Json(V2ListNetworksResponse {
        networks: page.iter().map(to_v2_network).collect(),
        next_page_token: next,
    }))
}

pub async fn get_network(
    State(engine): State<Engine>,
    Path(network_id): Path<NetworkId>,
) -> Result<Json<V2GetNetworkResponse>, ApiErr> {
    let n = engine
        .store
        .get_network(&network_id)
        .await?
        .ok_or_else(|| ApiErr::not_found(format!("network `{network_id}`")))?;
    Ok(Json(V2GetNetworkResponse {
        network: Some(to_v2_network(&n)),
    }))
}

pub async fn list_vault_networks(
    State(engine): State<Engine>,
    Path(vault_id): Path<VaultId>,
    Query(q): Query<PageParams>,
) -> Result<Json<V2ListVaultNetworksResponse>, ApiErr> {
    if engine.store.get_vault(&vault_id).await?.is_none() {
        return Err(ApiErr::not_found(format!("vault `{vault_id}`")));
    }
    let all = engine.store.list_networks().await?;
    let (page, next) = paginate(all, q.page_size, q.page_token.as_deref(), q.skip);
    Ok(Json(V2ListVaultNetworksResponse {
        networks: page.iter().map(to_v2_network).collect(),
        next_page_token: next,
    }))
}

pub async fn get_latest_batch_contract(
    State(engine): State<Engine>,
    Path(network_id): Path<NetworkId>,
) -> Result<Json<V2BatchContract>, ApiErr> {
    let n = engine
        .store
        .get_network(&network_id)
        .await?
        .ok_or_else(|| ApiErr::not_found(format!("network `{network_id}`")))?;
    let addr = n
        .batch_contract_address
        .ok_or_else(|| ApiErr::not_found(format!("no batch contract for `{network_id}`")))?;
    Ok(Json(V2BatchContract {
        name: Some(format!("{}/batchContracts/latest", n.id.resource_name())),
        address: Some(addr),
        network: Some(n.id.resource_name()),
    }))
}

/// Extract repeated query parameters like `?names=a&names=b`.
pub fn parse_repeated_param(raw: Option<&str>, key: &str) -> Vec<String> {
    let Some(qs) = raw else {
        return Vec::new();
    };
    serde_urlencoded::from_str::<Vec<(String, String)>>(qs)
        .unwrap_or_default()
        .into_iter()
        .filter(|(k, _)| k == key)
        .map(|(_, v)| v)
        .collect()
}

fn to_v2_vault(v: &VaultRow) -> V2Vault {
    V2Vault {
        name: Some(v.id.resource_name()),
        display_name: v.display_name.clone(),
        create_time: Some(v.created_at),
        archived: None,
        key_setup_mode: None,
    }
}

fn to_v2_asset(a: &AssetRecord) -> V2Asset {
    V2Asset {
        name: Some(a.id.resource_name()),
        display_name: Some(a.display_name.clone()),
        symbol: Some(a.symbol.clone()),
        network: Some(a.network.clone()),
        decimals: Some(a.decimals),
        ..V2Asset::default()
    }
}

fn to_v2_network(n: &NetworkRecord) -> V2Network {
    V2Network {
        name: Some(n.id.resource_name()),
        display_name: Some(n.display_name.clone()),
        testnet: Some(n.testnet),
        caip_details: Some(NetworkCaipDetails {
            chain_id: n.caip2.clone(),
            ..NetworkCaipDetails::default()
        }),
        status: Some(V2NetworkStatusEnum::Active),
        ..V2Network::default()
    }
}
