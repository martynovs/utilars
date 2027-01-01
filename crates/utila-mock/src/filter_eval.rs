//! Per-resource AIP-160 filter evaluation for `wallets`, `wallet_addresses`, and `transactions`.

use chrono::{DateTime, NaiveDate, Utc};
use utilars::{AssetId, TransactionId, TransactionRef, VaultId};

use crate::db::catalog::{bare_asset_id, bare_network_id};
use crate::db::{WalletAddressRow, WalletRow};
use crate::filter::{compare_str, compile_regex, CompOp, Expr, FilterError, Value};

/// Projection of a stored transaction for AIP-160 filtering.
#[derive(Debug, Clone)]
pub struct TxFilterRow {
    pub vault_id: VaultId,
    pub id: TransactionId,
    pub state: String,
    pub sub_type: String,
    pub spam: bool,
    pub created_at: DateTime<Utc>,
    pub from_wallet: Option<String>,
    pub to_wallet: Option<String>,
    pub from_address: Option<String>,
    pub to_address: Option<String>,
    pub pending_approver: Option<String>,
    pub asset_id: Option<AssetId>,
    pub sponsor: Option<String>,
    pub external_id: Option<String>,
    pub tx_hash: Option<String>,
}

/// Validate an AIP-160 filter expression against the wallet schema (even on empty lists).
pub fn validate_wallet(expr: &Expr) -> Result<(), FilterError> {
    let dummy = WalletRow {
        vault_id: utilars::VaultId::EMPTY,
        id: utilars::WalletId::EMPTY,
        display_name: String::new(),
        external: false,
        archived: false,
        networks: Vec::new(),
        created_at: chrono::DateTime::UNIX_EPOCH,
    };
    let _ = eval_wallet(expr, &dummy)?;
    Ok(())
}

/// Validate an AIP-160 filter expression against the wallet-address schema.
pub fn validate_address(expr: &Expr) -> Result<(), FilterError> {
    let dummy = WalletAddressRow {
        vault_id: utilars::VaultId::EMPTY,
        wallet_id: utilars::WalletId::EMPTY,
        id: utilars::AddressId::EMPTY,
        network: String::new(),
        address: String::new(),
        display_name: String::new(),
        created_at: chrono::DateTime::UNIX_EPOCH,
    };
    let _ = eval_address(expr, &dummy)?;
    Ok(())
}

/// Validate an AIP-160 filter expression against the transaction schema.
pub fn validate_transaction(expr: &Expr) -> Result<(), FilterError> {
    let dummy = TxFilterRow {
        vault_id: VaultId::EMPTY,
        id: TransactionId::EMPTY,
        state: String::new(),
        sub_type: String::new(),
        spam: false,
        created_at: DateTime::UNIX_EPOCH,
        from_wallet: None,
        to_wallet: None,
        from_address: None,
        to_address: None,
        pending_approver: None,
        asset_id: None,
        sponsor: None,
        external_id: None,
        tx_hash: None,
    };
    let _ = eval_transaction(expr, &dummy)?;
    Ok(())
}

/// Evaluate an AIP-160 filter expression against a [`WalletRow`].
pub fn eval_wallet(expr: &Expr, w: &WalletRow) -> Result<bool, FilterError> {
    eval_expr(expr, &|leaf| eval_wallet_leaf(leaf, w))
}

/// Evaluate an AIP-160 filter expression against a [`WalletAddressRow`].
pub fn eval_address(expr: &Expr, a: &WalletAddressRow) -> Result<bool, FilterError> {
    eval_expr(expr, &|leaf| eval_address_leaf(leaf, a))
}

/// Evaluate an AIP-160 filter expression against a [`TxFilterRow`].
pub fn eval_transaction(expr: &Expr, tx: &TxFilterRow) -> Result<bool, FilterError> {
    eval_expr(expr, &|leaf| eval_tx_leaf(leaf, tx))
}

fn eval_expr<F>(expr: &Expr, eval_leaf: &F) -> Result<bool, FilterError>
where
    F: Fn(&Expr) -> Result<bool, FilterError>,
{
    match expr {
        Expr::And(a, b) => {
            let lhs = eval_expr(a, eval_leaf)?;
            let rhs = eval_expr(b, eval_leaf)?;
            Ok(lhs && rhs)
        }
        Expr::Or(a, b) => {
            let lhs = eval_expr(a, eval_leaf)?;
            let rhs = eval_expr(b, eval_leaf)?;
            Ok(lhs || rhs)
        }
        Expr::Not(inner) => Ok(!eval_expr(inner, eval_leaf)?),
        leaf => eval_leaf(leaf),
    }
}

fn eval_wallet_leaf(leaf: &Expr, w: &WalletRow) -> Result<bool, FilterError> {
    match leaf {
        Expr::Flag { field, offset } => match field.as_str() {
            "external" => Ok(w.external),
            _ => Err(unknown_field(field, *offset)),
        },
        Expr::Compare {
            field,
            op,
            value,
            offset,
        } => match field.as_str() {
            "displayName" | "display_name" => Ok(compare_str(&w.display_name, *op, value.as_str())),
            "createTime" | "create_time" => {
                compare_timestamp(w.created_at, *op, value.as_str(), *offset)
            }
            "external" => {
                let b = value.as_bool().ok_or_else(|| FilterError {
                    offset: *offset,
                    message: "expected boolean value for `external`".into(),
                })?;
                Ok(match op {
                    CompOp::Eq => w.external == b,
                    CompOp::Ne => w.external != b,
                    _ => {
                        return Err(FilterError {
                            offset: *offset,
                            message: "unsupported operator for boolean field `external`".into(),
                        });
                    }
                })
            }
            _ => Err(unknown_field(field, *offset)),
        },
        Expr::Call { name, args, offset } => match name.as_str() {
            "wallet_archived" => {
                if !args.is_empty() {
                    return Err(FilterError {
                        offset: *offset,
                        message: "`wallet_archived()` takes no arguments".into(),
                    });
                }
                Ok(w.archived)
            }
            "has_label" => {
                require_non_empty(name, args, *offset)?;
                // Wallet Labels are deferred in v1, so no wallets carry labels.
                Ok(false)
            }
            "regex" => {
                let (field, re) = compile_regex(args, *offset)?;
                match field {
                    "displayName" | "display_name" => Ok(re.is_match(&w.display_name)),
                    _ => Err(unknown_field(field, *offset)),
                }
            }
            _ => Err(unknown_func(name, *offset)),
        },
        _ => Ok(false),
    }
}

fn eval_address_leaf(leaf: &Expr, a: &WalletAddressRow) -> Result<bool, FilterError> {
    match leaf {
        Expr::Call { name, args, offset } => {
            require_non_empty(name, args, *offset)?;
            match name.as_str() {
                "address" => Ok(args
                    .iter()
                    .any(|v| v.as_str().eq_ignore_ascii_case(&a.address))),
                "network" => Ok(args
                    .iter()
                    .any(|v| bare_network_id(v.as_str()) == bare_network_id(&a.network))),
                _ => Err(unknown_func(name, *offset)),
            }
        }
        Expr::Compare {
            field,
            op,
            value,
            offset,
        } => match field.as_str() {
            "address" => Ok(compare_str(&a.address, *op, value.as_str())),
            "network" => Ok(compare_str(
                bare_network_id(&a.network),
                *op,
                bare_network_id(value.as_str()),
            )),
            _ => Err(unknown_field(field, *offset)),
        },
        Expr::Flag { field, offset } => Err(unknown_field(field, *offset)),
        _ => Ok(false),
    }
}

fn eval_tx_leaf(leaf: &Expr, tx: &TxFilterRow) -> Result<bool, FilterError> {
    match leaf {
        Expr::Compare {
            field,
            op,
            value,
            offset,
        } => match field.as_str() {
            "create_time" | "createTime" => {
                compare_timestamp(tx.created_at, *op, value.as_str(), *offset)
            }
            "state" => Ok(compare_str(&tx.state, *op, value.as_str())),
            _ => Err(unknown_field(field, *offset)),
        },
        Expr::Call { name, args, offset } => {
            require_non_empty(name, args, *offset)?;
            eval_tx_call(name, args, *offset, tx)
        }
        Expr::Flag { field, offset } => Err(unknown_field(field, *offset)),
        _ => Ok(false),
    }
}

fn eval_tx_call(
    name: &str,
    args: &[Value],
    offset: usize,
    tx: &TxFilterRow,
) -> Result<bool, FilterError> {
    let full_name = TransactionRef::resource_name(&tx.vault_id, &tx.id);
    match name {
        "state" => Ok(args.iter().any(|v| v.as_str() == tx.state)),
        "sub_type" => Ok(args.iter().any(|v| v.as_str() == tx.sub_type)),
        "spam" => {
            let b = args
                .first()
                .and_then(Value::as_bool)
                .ok_or_else(|| FilterError {
                    offset,
                    message: "`spam(...)` expects a boolean argument".into(),
                })?;
            Ok(tx.spam == b)
        }
        "from_wallet" => Ok(opt_matches_any(tx.from_wallet.as_deref(), args)),
        "to_wallet" => Ok(opt_matches_any(tx.to_wallet.as_deref(), args)),
        "from_address" => Ok(opt_contains_ci(tx.from_address.as_deref(), args)),
        "to_address" => Ok(opt_contains_ci(tx.to_address.as_deref(), args)),
        "pending_user_approval" => Ok(opt_matches_any(tx.pending_approver.as_deref(), args)),
        "asset" => Ok(tx.asset_id.as_deref().is_some_and(|a| {
            args.iter()
                .any(|v| bare_asset_id(v.as_str()) == bare_asset_id(a))
        })),
        "sponsor" => Ok(opt_matches_any(tx.sponsor.as_deref(), args)),
        "external_id" => Ok(opt_matches_any(tx.external_id.as_deref(), args)),
        "name" => Ok(args
            .iter()
            .any(|v| v.as_str() == full_name || tx.id == v.as_str())),
        "tx_hash" => Ok(opt_matches_any(tx.tx_hash.as_deref(), args)),
        _ => Err(unknown_func(name, offset)),
    }
}

fn opt_matches_any(field: Option<&str>, args: &[Value]) -> bool {
    field.is_some_and(|f| args.iter().any(|v| v.as_str() == f))
}

fn opt_contains_ci(field: Option<&str>, args: &[Value]) -> bool {
    field.is_some_and(|f| {
        let lower = f.to_ascii_lowercase();
        args.iter()
            .any(|v| lower.contains(&v.as_str().to_ascii_lowercase()))
    })
}

fn require_non_empty(name: &str, args: &[Value], offset: usize) -> Result<(), FilterError> {
    if args.is_empty() {
        return Err(FilterError {
            offset,
            message: format!("function `{name}` requires at least 1 argument"),
        });
    }
    Ok(())
}

fn unknown_field(field: &str, offset: usize) -> FilterError {
    FilterError {
        offset,
        message: format!("unsupported filter field `{field}`"),
    }
}

fn unknown_func(name: &str, offset: usize) -> FilterError {
    FilterError {
        offset,
        message: format!("unsupported filter function `{name}`"),
    }
}

fn compare_timestamp(
    lhs: DateTime<Utc>,
    op: CompOp,
    rhs_raw: &str,
    offset: usize,
) -> Result<bool, FilterError> {
    let rhs = DateTime::parse_from_rfc3339(rhs_raw)
        .map(|d| d.with_timezone(&Utc))
        .or_else(|_| {
            NaiveDate::parse_from_str(rhs_raw, "%Y-%m-%d")
                .map(|d| d.and_hms_opt(0, 0, 0).unwrap_or_default().and_utc())
        })
        .map_err(|e| FilterError {
            offset,
            message: format!("invalid RFC-3339 timestamp `{rhs_raw}`: {e}"),
        })?;
    Ok(match op {
        CompOp::Eq => lhs == rhs,
        CompOp::Ne => lhs != rhs,
        CompOp::Lt => lhs < rhs,
        CompOp::Le => lhs <= rhs,
        CompOp::Gt => lhs > rhs,
        CompOp::Ge => lhs >= rhs,
    })
}
