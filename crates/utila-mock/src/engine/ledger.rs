//! Ledger-accurate balance reservation, settlement, and external counterparty accounting
//! using SQL ACID transactions and Optimistic Concurrency Control (OCC).

use std::future::Future;
use std::time::Duration;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::db::catalog::bare_asset_id;
use crate::db::{BalanceRow, DbTx, ExternalBalanceRow, Store};

const MAX_OCC_RETRIES: u32 = 16;

/// Balance mutation mode matching `testapi/common.tsp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BalanceMutationMode {
    #[default]
    Set,
    Credit,
    Debit,
}

/// Errors produced by ledger operations.
#[derive(Debug, Error)]
pub enum LedgerError {
    #[error("invalid decimal amount `{0}`")]
    InvalidAmount(String),
    #[error(
        "insufficient available balance for `{asset}`: available {available}, required {required}"
    )]
    InsufficientBalance {
        asset: String,
        available: Decimal,
        required: Decimal,
    },
    #[error("concurrent modification conflict; retries exhausted")]
    Conflict,
    #[error("storage error: {0}")]
    Storage(#[from] anyhow::Error),
}

/// Return `true` if a storage error represents a retryable SQLite busy/lock or Postgres
/// serialization conflict.
pub fn is_retryable_db_err(err: &anyhow::Error) -> bool {
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("database is locked")
        || msg.contains("database is busy")
        || msg.contains("could not serialize access")
        || msg.contains("deadlock detected")
}

/// Run an async OCC transaction closure, retrying on version conflict or transient DB contention.
pub async fn with_occ_retry<T, E, F, Fut>(
    mut op: F,
    is_conflict: impl Fn(&E) -> bool,
) -> Result<T, E>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let mut attempt = 0_u32;
    loop {
        match op().await {
            Ok(v) => return Ok(v),
            Err(e) if is_conflict(&e) && attempt < MAX_OCC_RETRIES => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(u64::from(attempt) * 2)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Parse a non-negative decimal amount string.
pub fn parse_decimal(raw: &str) -> Result<Decimal, LedgerError> {
    let val = raw
        .trim()
        .parse::<Decimal>()
        .map_err(|_parse_err| LedgerError::InvalidAmount(raw.to_string()))?;
    if val.is_sign_negative() {
        return Err(LedgerError::InvalidAmount(raw.to_string()));
    }
    Ok(val)
}

/// Set, credit, or debit a Utila wallet/address balance inside an active SQL transaction via OCC.
#[expect(
    clippy::too_many_arguments,
    reason = "explicit ledger key and mutation parameters"
)]
pub async fn mutate_wallet_balance_tx(
    store: &Store,
    db_tx: &mut DbTx<'_>,
    mode: BalanceMutationMode,
    vault_id: &str,
    wallet_id: &str,
    address_id: &str,
    asset_id: &str,
    amount_str: &str,
    frozen_str: Option<&str>,
) -> Result<BalanceRow, LedgerError> {
    let delta = parse_decimal(amount_str)?;
    let asset = bare_asset_id(asset_id);
    let existing = store
        .get_balance_tx(db_tx, vault_id, wallet_id, address_id, asset)
        .await?;
    let expected_ver = existing.as_ref().map(|b| b.version);
    let (cur_amt, cur_res, cur_frz) = match &existing {
        Some(b) => (
            parse_decimal(&b.amount).unwrap_or(Decimal::ZERO),
            parse_decimal(&b.reserved).unwrap_or(Decimal::ZERO),
            parse_decimal(&b.frozen).unwrap_or(Decimal::ZERO),
        ),
        None => (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO),
    };
    let next_amt = match mode {
        BalanceMutationMode::Set => delta,
        BalanceMutationMode::Credit => cur_amt + delta,
        BalanceMutationMode::Debit => (cur_amt - delta).max(Decimal::ZERO),
    };
    let next_frz = match frozen_str {
        Some(f) => parse_decimal(f)?,
        None => cur_frz,
    };
    let row = BalanceRow {
        vault_id: vault_id.into(),
        wallet_id: wallet_id.into(),
        address_id: address_id.into(),
        asset_id: asset.into(),
        amount: next_amt.normalize().to_string(),
        reserved: cur_res.normalize().to_string(),
        frozen: next_frz.normalize().to_string(),
        version: expected_ver.unwrap_or(0) + 1,
    };
    if !store.cas_balance_tx(db_tx, &row, expected_ver).await? {
        return Err(LedgerError::Conflict);
    }
    Ok(row)
}

/// Set, credit, or debit a Utila wallet/address balance (`address_id == ""` for wallet-level).
#[expect(
    clippy::too_many_arguments,
    reason = "explicit ledger key and mutation parameters"
)]
pub async fn mutate_wallet_balance(
    store: &Store,
    mode: BalanceMutationMode,
    vault_id: &str,
    wallet_id: &str,
    address_id: &str,
    asset_id: &str,
    amount_str: &str,
    frozen_str: Option<&str>,
) -> Result<BalanceRow, LedgerError> {
    with_occ_retry(
        || async {
            let mut db_tx = store.begin().await?;
            let row = mutate_wallet_balance_tx(
                store, &mut db_tx, mode, vault_id, wallet_id, address_id, asset_id, amount_str,
                frozen_str,
            )
            .await?;
            db_tx.commit().await?;
            Ok(row)
        },
        is_ledger_conflict,
    )
    .await
}

/// Check available balance (`amount - reserved - frozen`) and reserve `required` funds in flight
/// inside an active SQL transaction via OCC.
#[expect(
    clippy::too_many_arguments,
    reason = "explicit reservation key and parameters"
)]
pub async fn reserve_balance_tx(
    store: &Store,
    db_tx: &mut DbTx<'_>,
    vault_id: &str,
    wallet_id: &str,
    address_id: &str,
    asset_id: &str,
    required: Decimal,
    no_balance_check: bool,
) -> Result<(), LedgerError> {
    let asset = bare_asset_id(asset_id);
    let existing = store
        .get_balance_tx(db_tx, vault_id, wallet_id, address_id, asset)
        .await?;
    let expected_ver = existing.as_ref().map(|b| b.version);
    let (amt, res, frz) = match &existing {
        Some(b) => (
            parse_decimal(&b.amount).unwrap_or(Decimal::ZERO),
            parse_decimal(&b.reserved).unwrap_or(Decimal::ZERO),
            parse_decimal(&b.frozen).unwrap_or(Decimal::ZERO),
        ),
        None => (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO),
    };
    let available = (amt - res - frz).max(Decimal::ZERO);
    if !no_balance_check && available < required {
        return Err(LedgerError::InsufficientBalance {
            asset: asset.into(),
            available,
            required,
        });
    }
    let next = BalanceRow {
        vault_id: vault_id.into(),
        wallet_id: wallet_id.into(),
        address_id: address_id.into(),
        asset_id: asset.into(),
        amount: amt.normalize().to_string(),
        reserved: (res + required).normalize().to_string(),
        frozen: frz.normalize().to_string(),
        version: expected_ver.unwrap_or(0) + 1,
    };
    if !store.cas_balance_tx(db_tx, &next, expected_ver).await? {
        return Err(LedgerError::Conflict);
    }
    Ok(())
}

/// Release previously reserved funds inside an active SQL transaction via OCC.
pub async fn release_reservation_tx(
    store: &Store,
    db_tx: &mut DbTx<'_>,
    vault_id: &str,
    wallet_id: &str,
    address_id: &str,
    asset_id: &str,
    amount: Decimal,
) -> Result<(), LedgerError> {
    let asset = bare_asset_id(asset_id);
    let Some(mut row) = store
        .get_balance_tx(db_tx, vault_id, wallet_id, address_id, asset)
        .await?
    else {
        return Ok(());
    };
    let expected_ver = row.version;
    let res = parse_decimal(&row.reserved).unwrap_or(Decimal::ZERO);
    row.reserved = (res - amount).max(Decimal::ZERO).normalize().to_string();
    if !store
        .cas_balance_tx(db_tx, &row, Some(expected_ver))
        .await?
    {
        return Err(LedgerError::Conflict);
    }
    Ok(())
}

/// Settle a confirmed outgoing transfer inside an active SQL transaction via OCC.
pub async fn settle_outgoing_confirmed_tx(
    store: &Store,
    db_tx: &mut DbTx<'_>,
    vault_id: &str,
    wallet_id: &str,
    address_id: &str,
    asset_id: &str,
    destinations: &[(String, Decimal)],
) -> Result<(), LedgerError> {
    let asset = bare_asset_id(asset_id);
    let total: Decimal = destinations.iter().map(|(_, amt)| *amt).sum();

    if let Some(mut row) = store
        .get_balance_tx(db_tx, vault_id, wallet_id, address_id, asset)
        .await?
    {
        let expected_ver = row.version;
        let amt = parse_decimal(&row.amount).unwrap_or(Decimal::ZERO);
        let res = parse_decimal(&row.reserved).unwrap_or(Decimal::ZERO);
        row.amount = (amt - total).max(Decimal::ZERO).normalize().to_string();
        row.reserved = (res - total).max(Decimal::ZERO).normalize().to_string();
        if !store
            .cas_balance_tx(db_tx, &row, Some(expected_ver))
            .await?
        {
            return Err(LedgerError::Conflict);
        }
    }

    for (dest, amt) in destinations {
        credit_destination_tx(store, db_tx, asset, dest, *amt).await?;
    }
    Ok(())
}

/// Credit `amount` of `asset` to `dest` inside an active SQL transaction via OCC.
pub async fn credit_destination_tx(
    store: &Store,
    db_tx: &mut DbTx<'_>,
    asset_id: &str,
    dest: &str,
    amount: Decimal,
) -> Result<(), LedgerError> {
    if let Some((v, w, a)) = parse_wallet_or_addr_ref(dest) {
        let _ = mutate_wallet_balance_tx(
            store,
            db_tx,
            BalanceMutationMode::Credit,
            v,
            w,
            a,
            asset_id,
            &amount.normalize().to_string(),
            None,
        )
        .await?;
        return Ok(());
    }
    if let Some(addr_row) = store.find_address_by_value_tx(db_tx, dest).await? {
        let _ = mutate_wallet_balance_tx(
            store,
            db_tx,
            BalanceMutationMode::Credit,
            &addr_row.vault_id,
            &addr_row.wallet_id,
            "",
            asset_id,
            &amount.normalize().to_string(),
            None,
        )
        .await?;
        return Ok(());
    }
    let _ = mutate_external_balance_tx(
        store,
        db_tx,
        dest,
        asset_id,
        BalanceMutationMode::Credit,
        &amount.normalize().to_string(),
        None,
    )
    .await?;
    Ok(())
}

/// Set, credit, or debit an external counterparty address balance inside an active SQL transaction.
pub async fn mutate_external_balance_tx(
    store: &Store,
    db_tx: &mut DbTx<'_>,
    address: &str,
    asset_id: &str,
    mode: BalanceMutationMode,
    amount_str: &str,
    frozen_str: Option<&str>,
) -> Result<ExternalBalanceRow, LedgerError> {
    let delta = parse_decimal(amount_str)?;
    let asset = bare_asset_id(asset_id);
    let existing = store.get_external_balance_tx(db_tx, address, asset).await?;
    let expected_ver = existing.as_ref().map(|b| b.version);
    let (cur_amt, cur_frz) = match &existing {
        Some(b) => (
            parse_decimal(&b.amount).unwrap_or(Decimal::ZERO),
            parse_decimal(&b.frozen).unwrap_or(Decimal::ZERO),
        ),
        None => (Decimal::ZERO, Decimal::ZERO),
    };
    let next_amt = match mode {
        BalanceMutationMode::Set => delta,
        BalanceMutationMode::Credit => cur_amt + delta,
        BalanceMutationMode::Debit => (cur_amt - delta).max(Decimal::ZERO),
    };
    let next_frz = match frozen_str {
        Some(f) => parse_decimal(f)?,
        None => cur_frz,
    };
    let canonical_addr = match &existing {
        Some(b) => b.address.clone(),
        None if address.starts_with("0x") || address.starts_with("0X") => {
            address.to_ascii_lowercase()
        }
        None => address.into(),
    };
    let row = ExternalBalanceRow {
        address: canonical_addr,
        asset_id: asset.into(),
        amount: next_amt.normalize().to_string(),
        frozen: next_frz.normalize().to_string(),
        version: expected_ver.unwrap_or(0) + 1,
    };
    if !store
        .cas_external_balance_tx(db_tx, &row, expected_ver)
        .await?
    {
        return Err(LedgerError::Conflict);
    }
    Ok(row)
}

/// Set, credit, or debit an external counterparty address balance with automatic OCC retry.
pub async fn mutate_external_balance(
    store: &Store,
    address: &str,
    asset_id: &str,
    mode: BalanceMutationMode,
    amount_str: &str,
    frozen_str: Option<&str>,
) -> Result<ExternalBalanceRow, LedgerError> {
    with_occ_retry(
        || async {
            let mut db_tx = store.begin().await?;
            let row = mutate_external_balance_tx(
                store, &mut db_tx, address, asset_id, mode, amount_str, frozen_str,
            )
            .await?;
            db_tx.commit().await?;
            Ok(row)
        },
        is_ledger_conflict,
    )
    .await
}

pub fn is_ledger_conflict(err: &LedgerError) -> bool {
    matches!(err, LedgerError::Conflict)
        || matches!(err, LedgerError::Storage(e) if is_retryable_db_err(e))
}

/// Parse `vaults/{v}/wallets/{w}` or `vaults/{v}/wallets/{w}/addresses/{a}`.
pub fn parse_wallet_or_addr_ref(raw: &str) -> Option<(&str, &str, &str)> {
    let parts: Vec<&str> = raw.split('/').collect();
    match parts.as_slice() {
        ["vaults", v, "wallets", w] => Some((v, w, "")),
        ["vaults", v, "wallets", w, "addresses", a] => Some((v, w, a)),
        _ => None,
    }
}
