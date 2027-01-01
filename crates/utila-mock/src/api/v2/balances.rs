//! Balances & UTXOs `/v2/*` handlers.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::response::{IntoResponse as _, Response};
use axum::Json;
use rust_decimal::Decimal;
use serde::Deserialize;
use utilars::wire::{
    ApiV2utxo, V2Balance, V2QueryBalancesResponse, V2QueryWalletAddressBalancesResponse,
    V2QueryWalletBalancesResponse, V2QueryWalletUtxOsResponse,
    V2RefreshAssetAddressBalanceResponse, V2UtxoState, V2WalletAddressBalance, V2WalletBalance,
};

use crate::api::{paginate, ApiErr};
use crate::db::catalog::bare_asset_id;
use crate::db::{BalanceRow, UtxoRow};
use crate::engine::ledger::parse_decimal;
use crate::engine::Engine;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueryBody {
    pub page_size: Option<usize>,
    pub page_token: Option<String>,
    pub network: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshBody {
    pub asset: Option<String>,
    pub address: Option<String>,
}

/// Dispatch `POST /v2/vaults/{vaultId}:{action}` (`queryBalances`, `refreshAssetAddressBalance`).
pub async fn vault_post_action(
    State(engine): State<Engine>,
    Path(vault_action): Path<String>,
    body: Bytes,
) -> Result<Response, ApiErr> {
    let Some((vault_id, action)) = vault_action.split_once(':') else {
        return Err(ApiErr::not_found(format!(
            "unknown vault endpoint `{vault_action}`"
        )));
    };
    match action {
        "queryBalances" => {
            let q: QueryBody = serde_json::from_slice(&body).unwrap_or_default();
            let all = engine.store.list_balances(vault_id, None, None).await?;
            let aggregated = aggregate_vault_balances(vault_id, &all);
            let (page, next) = paginate(aggregated, q.page_size, q.page_token.as_deref(), None);
            let mut balances = Vec::with_capacity(page.len());
            for b in &page {
                balances.push(to_v2_balance(&engine, b).await?);
            }
            Ok(Json(V2QueryBalancesResponse {
                balances,
                next_page_token: next,
                ..V2QueryBalancesResponse::default()
            })
            .into_response())
        }
        "refreshAssetAddressBalance" => {
            let req: RefreshBody = serde_json::from_slice(&body).unwrap_or_default();
            let asset = req.asset.as_deref().map_or_default(bare_asset_id);
            let matched = match req.address.as_deref() {
                Some(addr) => {
                    if let Some(addr_row) = engine
                        .store
                        .find_address_by_value(addr)
                        .await?
                        .filter(|a| a.vault_id == vault_id)
                    {
                        let rows = engine
                            .store
                            .list_balances(vault_id, Some(&addr_row.wallet_id), None)
                            .await?;
                        rows.iter()
                            .find(|b| b.asset_id == asset && b.address_id == addr_row.id)
                            .or_else(|| {
                                rows.iter()
                                    .find(|b| b.asset_id == asset && b.address_id.is_empty())
                            })
                            .cloned()
                    } else {
                        None
                    }
                }
                None => engine
                    .store
                    .list_balances(vault_id, None, None)
                    .await?
                    .into_iter()
                    .find(|b| b.asset_id == asset),
            };
            let found = matched.unwrap_or(BalanceRow {
                vault_id: vault_id.into(),
                wallet_id: utilars::WalletId::EMPTY,
                address_id: utilars::AddressId::EMPTY,
                asset_id: asset.into(),
                amount: "0".into(),
                reserved: "0".into(),
                frozen: "0".into(),
                version: 0,
            });
            let bal = to_v2_balance(&engine, &found).await?;
            Ok(Json(V2RefreshAssetAddressBalanceResponse {
                balance: Some(bal),
                ..V2RefreshAssetAddressBalanceResponse::default()
            })
            .into_response())
        }
        _ => Err(ApiErr::unimplemented(&format!(
            "/v2/vaults/{vault_id}:{action}"
        ))),
    }
}

fn aggregate_vault_balances(vault_id: &str, rows: &[BalanceRow]) -> Vec<BalanceRow> {
    let mut totals: BTreeMap<&str, (Decimal, Decimal)> = BTreeMap::new();
    for r in rows {
        let entry = totals
            .entry(r.asset_id.as_str())
            .or_insert((Decimal::ZERO, Decimal::ZERO));
        entry.0 += parse_decimal(&r.amount).unwrap_or(Decimal::ZERO);
        entry.1 += parse_decimal(&r.frozen).unwrap_or(Decimal::ZERO);
    }
    totals
        .into_iter()
        .map(|(asset_id, (amt, frz))| BalanceRow {
            vault_id: vault_id.into(),
            wallet_id: utilars::WalletId::EMPTY,
            address_id: utilars::AddressId::EMPTY,
            asset_id: asset_id.into(),
            amount: amt.normalize().to_string(),
            reserved: "0".into(),
            frozen: frz.normalize().to_string(),
            version: 0,
        })
        .collect()
}

pub async fn query_wallet_balances(
    engine: &Engine,
    vault_id: &str,
    wallet_id: &str,
    body: &Bytes,
) -> Result<Json<V2QueryWalletBalancesResponse>, ApiErr> {
    let q: QueryBody = serde_json::from_slice(body).unwrap_or_default();
    let wallet_filter = (wallet_id != "-").then_some(wallet_id);
    let all = engine
        .store
        .list_balances(vault_id, wallet_filter, None)
        .await?;
    let (page, next) = paginate(all, q.page_size, q.page_token.as_deref(), None);
    let mut wallet_balances = Vec::with_capacity(page.len());
    for b in &page {
        wallet_balances.push(to_v2_wallet_balance(engine, b).await?);
    }
    Ok(Json(V2QueryWalletBalancesResponse {
        wallet_balances,
        next_page_token: next,
        ..V2QueryWalletBalancesResponse::default()
    }))
}

pub async fn query_wallet_utxos(
    engine: &Engine,
    vault_id: &str,
    wallet_id: &str,
    body: &Bytes,
) -> Result<Json<V2QueryWalletUtxOsResponse>, ApiErr> {
    let q: QueryBody = serde_json::from_slice(body).unwrap_or_default();
    let wid = (wallet_id != "-").then_some(wallet_id);
    let mut all = engine.store.list_utxos(vault_id, wid).await?;
    if let Some(net) = q.network.as_deref().filter(|s| !s.is_empty()) {
        let bare = crate::db::catalog::bare_network_id(net);
        all.retain(|u| crate::db::catalog::bare_network_id(&u.network) == bare);
    }
    let (page, next) = paginate(all, q.page_size, q.page_token.as_deref(), None);
    let utxos = page.iter().map(to_v2_utxo).collect();
    Ok(Json(V2QueryWalletUtxOsResponse {
        utxos,
        next_page_token: next,
        ..V2QueryWalletUtxOsResponse::default()
    }))
}

/// Dispatch `POST /v2/vaults/{vaultId}/wallets/{walletId}/addresses/{addressId}:queryBalances`.
pub async fn address_post_action(
    State(engine): State<Engine>,
    Path((vault_id, wallet_id, addr_action)): Path<(String, String, String)>,
    body: Bytes,
) -> Result<Json<V2QueryWalletAddressBalancesResponse>, ApiErr> {
    let Some((address_id, action)) = addr_action.split_once(':') else {
        return Err(ApiErr::not_found(format!(
            "unknown address endpoint `{addr_action}`"
        )));
    };
    if action != "queryBalances" {
        return Err(ApiErr::unimplemented(&format!(
            "/v2/vaults/{vault_id}/wallets/{wallet_id}/addresses/{address_id}:{action}"
        )));
    }
    let q: QueryBody = serde_json::from_slice(&body).unwrap_or_default();
    let wallet_filter = (wallet_id != "-").then_some(wallet_id.as_str());
    let addr_filter = (address_id != "-").then_some(address_id);
    let mut all = engine
        .store
        .list_balances(&vault_id, wallet_filter, addr_filter)
        .await?;
    if all.is_empty() && addr_filter.is_some() {
        all = engine
            .store
            .list_balances(&vault_id, wallet_filter, Some(""))
            .await?;
    }
    let (page, next) = paginate(all, q.page_size, q.page_token.as_deref(), None);
    let mut wallet_address_balances = Vec::with_capacity(page.len());
    for b in &page {
        let eff_addr = if !b.address_id.is_empty() {
            b.address_id.as_str()
        } else if address_id != "-" {
            address_id
        } else {
            "addr-0"
        };
        wallet_address_balances.push(
            to_v2_wallet_address_balance(
                &engine,
                b,
                format!(
                    "vaults/{vault_id}/wallets/{}/addresses/{eff_addr}",
                    b.wallet_id
                ),
            )
            .await?,
        );
    }
    Ok(Json(V2QueryWalletAddressBalancesResponse {
        wallet_address_balances,
        next_page_token: next,
        ..V2QueryWalletAddressBalancesResponse::default()
    }))
}

async fn scaled_balance_parts(
    engine: &Engine,
    b: &BalanceRow,
) -> Result<(String, String, String), ApiErr> {
    let decimals = engine
        .store
        .get_asset(&b.asset_id)
        .await?
        .map_or(0, |a| a.decimals);
    Ok((
        b.asset_id.resource_name(),
        to_base_units(&b.amount, decimals),
        to_base_units(&b.frozen, decimals),
    ))
}

async fn to_v2_balance(engine: &Engine, b: &BalanceRow) -> Result<V2Balance, ApiErr> {
    let (asset, raw_value, frozen_value) = scaled_balance_parts(engine, b).await?;
    Ok(V2Balance {
        asset: Some(asset),
        raw_value: Some(raw_value),
        value: Some(b.amount.clone()),
        frozen_value: Some(frozen_value),
        ..V2Balance::default()
    })
}

async fn to_v2_wallet_balance(engine: &Engine, b: &BalanceRow) -> Result<V2WalletBalance, ApiErr> {
    let (asset, raw_value, frozen_value) = scaled_balance_parts(engine, b).await?;
    Ok(V2WalletBalance {
        asset: Some(asset),
        wallet: Some(utilars::WalletRef::resource_name(&b.vault_id, &b.wallet_id)),
        raw_value: Some(raw_value),
        value: Some(b.amount.clone()),
        frozen_value: Some(frozen_value),
        ..V2WalletBalance::default()
    })
}

async fn to_v2_wallet_address_balance(
    engine: &Engine,
    b: &BalanceRow,
    wallet_address: String,
) -> Result<V2WalletAddressBalance, ApiErr> {
    let (asset, raw_value, frozen_value) = scaled_balance_parts(engine, b).await?;
    Ok(V2WalletAddressBalance {
        asset: Some(asset),
        wallet_address: Some(wallet_address),
        raw_value: Some(raw_value),
        value: Some(b.amount.clone()),
        frozen_value: Some(frozen_value),
        ..V2WalletAddressBalance::default()
    })
}

fn to_v2_utxo(u: &UtxoRow) -> ApiV2utxo {
    let state = match u.state.as_str() {
        "LOCKED" => V2UtxoState::Locked,
        "FROZEN" => V2UtxoState::Frozen,
        _ => V2UtxoState::Available,
    };
    ApiV2utxo {
        wallet_address: Some(format!(
            "vaults/{}/wallets/{}/addresses/{}",
            u.vault_id, u.wallet_id, u.address_id
        )),
        network: Some(u.network.clone()),
        tx_hash: Some(u.tx_hash.clone()),
        vout: i32::try_from(u.vout).ok(),
        value: Some(u.value.clone()),
        state: Some(state),
        script_type: u.script_type.clone(),
        confirmations: i32::try_from(u.confirmations).ok(),
        create_time: Some(u.created_at),
        ..ApiV2utxo::default()
    }
}

pub fn to_base_units(decimal_str: &str, decimals: i32) -> String {
    let val = parse_decimal(decimal_str).unwrap_or(Decimal::ZERO);
    let exp = u32::try_from(decimals.max(0)).unwrap_or(0);
    let factor = Decimal::from(10_u64.saturating_pow(exp.min(18)));
    val.checked_mul(factor).map_or_else(
        || scale_decimal_string(&val.normalize().to_string(), exp),
        |v| v.trunc().to_string(),
    )
}

pub fn scale_decimal_string(s: &str, decimals: u32) -> String {
    let (int_part, frac_part) = s.split_once('.').unwrap_or((s, ""));
    let dec = usize::try_from(decimals).unwrap_or(0);
    let mut digits = String::from(int_part);
    if frac_part.len() >= dec {
        digits.push_str(frac_part.get(..dec).unwrap_or(""));
    } else {
        digits.push_str(frac_part);
        for _ in 0..(dec - frac_part.len()) {
            digits.push('0');
        }
    }
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".into()
    } else {
        trimmed.into()
    }
}
