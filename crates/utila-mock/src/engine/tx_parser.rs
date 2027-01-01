//! Transaction initiation detail parsing and state classification helpers.

use rust_decimal::Decimal;
use serde_json::Value;
use utilars::wire::{TransactionsInitiateTransactionBody, V2TransactionStateEnum};

use crate::db::catalog::bare_asset_id;
use crate::db::Store;
use crate::engine::ledger::{
    is_ledger_conflict, is_retryable_db_err, parse_decimal, parse_wallet_or_addr_ref,
};
use crate::engine::transactions::TxError;

pub(crate) struct ParsedDetails {
    pub sub_type: String,
    pub network: Option<String>,
    pub asset_id: Option<String>,
    pub source_wallet_id: Option<String>,
    pub source_address_id: String,
    pub from_address: Option<String>,
    pub to_wallet: Option<String>,
    pub sponsor: Option<String>,
    pub destinations: Vec<(String, Decimal)>,
}

pub(crate) async fn parse_initiate_details(
    vault_id: &str,
    req: &TransactionsInitiateTransactionBody,
    store: &Store,
) -> Result<ParsedDetails, TxError> {
    let details = &req.details;
    if let Some(at) = &details.asset_transfer {
        let amt = parse_decimal(&at.amount)?;
        let asset = bare_asset_id(&at.asset).to_string();
        let (wid, aid, from_addr) = resolve_source(vault_id, &at.source, store).await?;
        let network = store.get_asset(&asset).await?.map(|a| a.network);
        let to_wallet = parse_wallet_or_addr_ref(&at.destination).map(|(v, w, _)| {
            utilars::WalletRef::resource_name(&utilars::VaultId::new(v), &utilars::WalletId::new(w))
        });
        return Ok(ParsedDetails {
            sub_type: if asset.starts_with("native.") {
                "NATIVE_TRANSFER".into()
            } else {
                "TOKEN_TRANSFER".into()
            },
            network,
            asset_id: Some(asset),
            source_wallet_id: wid,
            source_address_id: aid,
            from_address: from_addr,
            to_wallet,
            sponsor: at.sponsor.clone(),
            destinations: vec![(at.destination.clone(), amt)],
        });
    }
    if let Some(bt) = &details.asset_batch_transfer {
        let asset = bare_asset_id(&bt.asset).to_string();
        let (wid, aid, from_addr) = resolve_source(vault_id, &bt.source, store).await?;
        let network = store.get_asset(&asset).await?.map(|a| a.network);
        let mut dests = Vec::with_capacity(bt.destinations.len());
        for d in &bt.destinations {
            dests.push((d.destination.clone(), parse_decimal(&d.amount)?));
        }
        return Ok(ParsedDetails {
            sub_type: "BATCH_TRANSFER".into(),
            network,
            asset_id: Some(asset),
            source_wallet_id: wid,
            source_address_id: aid,
            from_address: from_addr,
            to_wallet: None,
            sponsor: bt.sponsor.clone(),
            destinations: dests,
        });
    }
    // Raw chain / message-signing kinds progress through lifecycle without mutating balances.
    let (sub_type, from_addr, to_addr, network) = if let Some(e) = &details.evm_transaction {
        (
            "CONTRACT_CALL",
            Some(e.from_address.clone()),
            e.to_address.clone(),
            Some(e.network.clone()),
        )
    } else if let Some(ps) = &details.evm_personal_sign {
        ("PERSONAL_SIGN", Some(ps.from_address.clone()), None, None)
    } else if let Some(td) = &details.evm_sign_typed_data_v4 {
        ("SIGN_TYPED_DATA", Some(td.from_address.clone()), None, None)
    } else if let Some(ad) = &details.evm_account_delegation {
        (
            "EVM_ACCOUNT_DELEGATION",
            Some(ad.from_address.clone()),
            Some(ad.contract_address.clone()),
            None,
        )
    } else {
        ("GENERIC_TRANSACTION", None, None, None)
    };
    Ok(ParsedDetails {
        sub_type: sub_type.into(),
        network,
        asset_id: None,
        source_wallet_id: None,
        source_address_id: String::new(),
        from_address: from_addr,
        to_wallet: None,
        sponsor: None,
        destinations: to_addr.into_iter().map(|d| (d, Decimal::ZERO)).collect(),
    })
}

async fn resolve_source(
    vault_id: &str,
    source: &str,
    store: &Store,
) -> Result<(Option<String>, String, Option<String>), TxError> {
    if let Some((v, w, a)) = parse_wallet_or_addr_ref(source) {
        if v != vault_id {
            return Err(TxError::InvalidArgument(format!(
                "source `{source}` belongs to vault `{v}`, not `{vault_id}`"
            )));
        }
        let addr_val = if a.is_empty() {
            store
                .list_addresses(vault_id, w)
                .await?
                .first()
                .map(|r| r.address.clone())
        } else {
            store.get_address(vault_id, w, a).await?.map(|r| r.address)
        };
        return Ok((Some(w.into()), a.into(), addr_val));
    }
    if let Some(addr_row) = store.find_address_by_value(source).await? {
        if addr_row.vault_id != vault_id {
            return Err(TxError::InvalidArgument(format!(
                "source address `{source}` belongs to vault `{}`, not `{vault_id}`",
                addr_row.vault_id
            )));
        }
        return Ok((
            Some(addr_row.wallet_id.to_string()),
            String::new(),
            Some(addr_row.address),
        ));
    }
    Ok((None, String::new(), Some(source.into())))
}

pub(crate) fn is_tx_conflict(err: &TxError) -> bool {
    matches!(err, TxError::Ledger(le) if is_ledger_conflict(le))
        || matches!(err, TxError::Internal(e) if is_retryable_db_err(e))
}

/// Whether a wire transaction state string is terminal (no further v2 lifecycle actions allowed).
pub fn is_terminal_state(state: &str) -> bool {
    matches!(
        state,
        "CONFIRMED"
            | "CANCELED"
            | "FAILED"
            | "MINED_FAILED"
            | "DECLINED"
            | "DECLINED_BY_AML_POLICY"
            | "DROPPED"
            | "EXPIRED"
    )
}

pub(crate) const fn is_terminal_failure(state: V2TransactionStateEnum) -> bool {
    matches!(
        state,
        V2TransactionStateEnum::Canceled
            | V2TransactionStateEnum::Failed
            | V2TransactionStateEnum::MinedFailed
            | V2TransactionStateEnum::Declined
            | V2TransactionStateEnum::DeclinedByAmlPolicy
            | V2TransactionStateEnum::Dropped
            | V2TransactionStateEnum::Expired
    )
}

pub(crate) fn enum_to_wire(state: V2TransactionStateEnum) -> String {
    serde_json::to_value(state)
        .ok()
        .and_then(|v| v.as_str().map(ToString::to_string))
        .unwrap_or_else(|| "AWAITING_APPROVAL".into())
}

pub(crate) fn wire_to_state(s: &str) -> V2TransactionStateEnum {
    serde_json::from_value(Value::String(s.into()))
        .unwrap_or(V2TransactionStateEnum::AwaitingApproval)
}
