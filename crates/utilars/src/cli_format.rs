//! Output formatting (tables and curated JSON projections) for the `utilars` demo CLI.

use anyhow::{Context as _, Result};
use serde_json::{json, Value};
use utilars::webhook::Event;
use utilars::{
    Amount, Balance, EvmAuthorization, EvmGas, EvmSubmission, EvmTransactionDetails, Network,
    ResolvedAsset, ResourceName, Transaction, TransactionRef, TransactionRequest, Transfer, Vault,
    Wallet, WalletAddress,
};

/// Print a left-aligned text table (kubectl-style): an uppercase header row followed by body
/// rows, each column padded to its widest cell. No separator lines; columns split by two spaces.
fn print_table(headers: &[&str], rows: &[Vec<String>]) {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if let Some(w) = widths.get_mut(i) {
                *w = (*w).max(cell.chars().count());
            }
        }
    }
    let render = |cells: &[String]| {
        cells
            .iter()
            .enumerate()
            .map(|(i, c)| format!("{c:<width$}", width = widths.get(i).copied().unwrap_or(0)))
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_string()
    };
    let header_cells: Vec<String> = headers.iter().map(|h| (*h).to_string()).collect();
    println!("{}", render(&header_cells));
    for row in rows {
        println!("{}", render(row));
    }
}

/// Emit a list of curated rows — always a list shape, even for a single element: a pretty JSON
/// array under `--json`, else a table whose columns are the `(header, json-key)` pairs, pulling
/// each cell out of the row object by key. (Single-object JSON is only for commands that inherently
/// return one thing — see [`emit_one`].)
pub(crate) fn emit_list(json: bool, columns: &[(&str, &str)], items: &[Value]) -> Result<()> {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(items).context("serializing JSON")?
        );
    } else {
        let headers: Vec<&str> = columns.iter().map(|(h, _)| *h).collect();
        let rows: Vec<Vec<String>> = items
            .iter()
            .map(|it| columns.iter().map(|(_, k)| cell(it.get(*k))).collect())
            .collect();
        print_table(&headers, &rows);
    }
    Ok(())
}

/// Emit a single curated object as pretty JSON. Used for `get`-one and rich results, which don't
/// fit columns — they print as JSON in both modes (the `--json` flag only toggles list rendering).
pub(crate) fn emit_one(value: &Value) -> Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(value).context("serializing JSON")?
    );
    Ok(())
}

/// The human-mode trailing count line (`— N foo(s)`), suppressed under `--json` to keep the
/// output a single parseable document.
pub(crate) fn footer(json: bool, count: usize, noun: &str) {
    if !json {
        println!("— {count} {noun}(s)");
    }
}

/// Format a JSON value as a table cell: scalars verbatim, arrays comma-joined, null/absent blank.
fn cell(value: Option<&Value>) -> String {
    match value {
        None => String::new(),
        Some(Value::Array(items)) => items.iter().map(scalar_str).collect::<Vec<_>>().join(", "),
        Some(other) => scalar_str(other),
    }
}

/// One JSON scalar as a display string (nested arrays/objects fall back to compact JSON).
fn scalar_str(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// The bare id from a resource name, falling back to the full name when it isn't the canonical
/// shape. (Local helper so each builder stays a flat `json!`.)
pub(crate) fn vault_json(v: Vault) -> Value {
    let Vault {
        name,
        display_name,
        archived,
        create_time,
    } = v;
    let id = name
        .as_ref()
        .map_or_else(|| name.to_string(), |r| r.vault.to_string());
    json!({
        "id": id,
        "display_name": display_name,
        "archived": archived,
        "created": create_time.map(|t| t.to_rfc3339()),
    })
}

pub(crate) fn network_json(n: Network) -> Value {
    let id = n
        .name
        .as_ref()
        .map_or_else(|| n.name.to_string(), |r| r.network.to_string());
    json!({
        "id": id,
        "display_name": n.display_name,
        "native_asset": n.native_asset.map(|a| a.as_str().to_string()),
        "status": n.status.map(|s| format!("{s:?}")),
        "testnet": n.testnet,
        "custom": n.custom,
    })
}

pub(crate) fn wallet_json(w: Wallet) -> Value {
    let Wallet {
        name,
        display_name,
        networks,
        archived,
        external,
        has_frozen_assets: _,
    } = w;
    let id = name
        .as_ref()
        .map_or_else(|| name.to_string(), |r| r.wallet.to_string());
    let networks: Vec<String> = networks.iter().map(|n| n.as_str().to_string()).collect();
    json!({
        "id": id,
        "display_name": display_name,
        "networks": networks,
        "archived": archived,
        "external": external,
    })
}

pub(crate) fn wallet_address_json(a: WalletAddress) -> Value {
    let WalletAddress {
        name,
        address,
        display_name,
        network,
        format,
        kind,
        key,
        note,
    } = a;
    let id = name
        .as_ref()
        .map_or_else(|| name.to_string(), |r| r.address.to_string());
    json!({
        "id": id,
        "address": address,
        "network": network.as_str(),
        "display_name": display_name,
        "format": format,
        "type": kind,
        "key": key,
        "note": note,
    })
}

pub(crate) fn asset_json(a: ResolvedAsset) -> Value {
    let ResolvedAsset {
        id,
        decimals,
        symbol,
    } = a;
    json!({
        "id": id.as_str(),
        "symbol": symbol,
        "decimals": decimals,
    })
}

pub(crate) fn balance_json(b: Balance) -> Value {
    let Balance {
        asset,
        amount,
        frozen,
    } = b;
    let decimals = asset.decimals();
    json!({
        "asset": asset.id().as_str(),
        "symbol": asset.symbol(),
        "amount": amount_str(amount, decimals),
        "frozen": amount_str(frozen, decimals),
    })
}

/// Render a base-unit [`Amount`] as a human decimal using the asset's `decimals`. Falls back to
/// the exact base-unit integer when decimals are unknown (asset unresolved) or the value overflows
/// `Decimal`. Trailing zeros are trimmed (`225.000000` → `225`).
fn amount_str(amount: Amount, decimals: Option<u32>) -> String {
    match decimals {
        Some(d) => amount
            .to_decimal(d)
            .map_or_else(|_| amount.to_string(), |dec| dec.normalize().to_string()),
        None => amount.to_string(),
    }
}

pub(crate) fn transaction_json(t: Transaction) -> Value {
    let id = t
        .name
        .as_ref()
        .map_or_else(|| t.name.to_string(), |r| r.transaction.to_string());
    json!({
        "id": id,
        "network": t.network.map(|n| n.as_str().to_string()),
        "state": t.state.map(|s| format!("{s:?}")),
        "kind": t.kind.map(|k| format!("{k:?}")),
        "sub_type": t.sub_type,
        "hash": t.hash,
        "block_number": t.block_number,
        "created": t.create_time.map(|x| x.to_rfc3339()),
        "mined": t.mine_time.map(|x| x.to_rfc3339()),
        "confirmed": t.confirm_time.map(|x| x.to_rfc3339()),
        "request": t.request.map(request_json),
        "transfers": t.transfers.into_iter().map(transfer_json).collect::<Vec<_>>(),
        "evm_transaction": t.evm_transaction.map(evm_transaction_json),
        "evm_account_delegation": t.evm_account_delegation.map(authorization_json),
        "designated_signers": t
            .designated_signers
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
    })
}

fn request_json(r: TransactionRequest) -> Value {
    json!({
        "external_id": r.external_id,
        "source_wallet": r.source_wallet.map(|n| n.to_string()),
        "sponsor_wallet": r.sponsor_wallet.map(|n| n.to_string()),
        "evm_submission": r.evm_submission.map(|n| n.to_string()),
        "blocking_transaction": r.blocking_transaction.map(|n| n.to_string()),
    })
}

fn transfer_json(t: Transfer) -> Value {
    json!({
        "asset": t.asset.map(|a| a.as_str().to_string()),
        "amount": t.amount.map(|a| a.to_string()),
        "source_address": t.source_address,
        "destination_address": t.destination_address,
    })
}

fn evm_transaction_json(t: EvmTransactionDetails) -> Value {
    json!({
        "from_address": t.from_address,
        "to_address": t.to_address,
        "nonce": t.nonce,
        "chain_id": t.chain_id,
        "fee": t.fee.map(gas_json),
        "authorizations": t
            .authorizations
            .into_iter()
            .map(authorization_json)
            .collect::<Vec<_>>(),
    })
}

fn gas_json(g: EvmGas) -> Value {
    let EvmGas {
        gas_limit,
        gas_used,
        gas_price,
        max_fee_per_gas,
        max_priority_fee_per_gas,
    } = g;
    json!({
        "gas_limit": gas_limit,
        "gas_used": gas_used,
        "gas_price": gas_price,
        "max_fee_per_gas": max_fee_per_gas,
        "max_priority_fee_per_gas": max_priority_fee_per_gas,
    })
}

fn authorization_json(a: EvmAuthorization) -> Value {
    let EvmAuthorization {
        signer,
        contract_address,
        chain_id,
        nonce,
    } = a;
    json!({
        "signer": signer,
        "contract_address": contract_address,
        "chain_id": chain_id,
        "nonce": nonce,
    })
}

pub(crate) fn evm_submission_json(s: EvmSubmission) -> Value {
    let names = |list: Vec<ResourceName<TransactionRef>>| {
        list.iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    json!({
        "name": s.name.to_string(),
        "authorization_transactions": names(s.authorization_transactions),
        "user_op_transactions": names(s.user_op_transactions),
        "last_submitting_transaction": s.last_submitting_transaction.map(|n| n.to_string()),
    })
}

/// Curate a webhook event into a flat object (`type` + envelope id + the referenced resource).
pub(crate) fn event_json(e: &Event) -> Value {
    match e {
        Event::TransactionCreated { id, transaction } => {
            json!({ "type": "TRANSACTION_CREATED", "id": id, "transaction": transaction.to_string() })
        }
        Event::TransactionStateUpdated {
            id,
            transaction,
            new_state,
        } => json!({
            "type": "TRANSACTION_STATE_UPDATED",
            "id": id,
            "transaction": transaction.to_string(),
            "new_state": format!("{new_state:?}"),
        }),
        Event::TransactionAmlScreeningResultReady {
            id,
            transaction,
            action,
        } => json!({
            "type": "TRANSACTION_AML_SCREENING_RESULT_READY",
            "id": id,
            "transaction": transaction.to_string(),
            "action": format!("{action:?}"),
        }),
        Event::WalletCreated { id, wallet } => {
            json!({ "type": "WALLET_CREATED", "id": id, "wallet": wallet.to_string() })
        }
        Event::WalletAddressCreated { id, address } => {
            json!({ "type": "WALLET_ADDRESS_CREATED", "id": id, "address": address.to_string() })
        }
        Event::Test { id, vault } => json!({ "type": "TEST", "id": id, "vault": vault.as_str() }),
        Event::Unknown { id, vault } => {
            json!({ "type": "UNKNOWN", "id": id, "vault": vault.as_str() })
        }
        // `Event` is `#[non_exhaustive]`: a future variant this CLI predates.
        _ => json!({ "type": "OTHER" }),
    }
}
