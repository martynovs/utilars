//! Row-to-struct mappers and fault action serialization helpers for [`SqlRepo`].

use chrono::{DateTime, Utc};
use sqlx::Row as _;
use utilars::{AddressId, AssetId, NetworkId, TransactionId, VaultId, WalletId};

use crate::db::catalog::{AssetRecord, NetworkRecord};
use crate::db::repo::SqlRepo;
use crate::db::{
    BalanceRow, DbDialect, ExternalBalanceRow, TransactionRow, UtxoRow, WalletAddressRow, WalletRow,
};
use crate::faults::{FaultAction, FaultMatch, FaultRule};
use crate::filter_eval::TxFilterRow;
use crate::webhooks::{WebhookDelivery, WebhookDeliveryStatus};

impl From<&TransactionRow> for TxFilterRow {
    fn from(t: &TransactionRow) -> Self {
        Self {
            vault_id: t.vault_id.clone(),
            id: t.id.clone(),
            state: t.state.clone(),
            sub_type: t.sub_type.clone(),
            spam: t.spam,
            created_at: t.created_at,
            from_wallet: t.from_wallet.clone(),
            to_wallet: t.to_wallet.clone(),
            from_address: t.from_address.clone(),
            to_address: t.to_address.clone(),
            pending_approver: t.pending_approver.clone(),
            asset_id: t.asset_id.clone(),
            sponsor: t.sponsor.clone(),
            external_id: t.external_id.clone(),
            tx_hash: t.tx_hash.clone(),
        }
    }
}

pub(super) struct FaultActionCols {
    pub kind: &'static str,
    pub status: Option<i32>,
    pub code: Option<i32>,
    pub message: Option<String>,
    pub delay_ms: Option<i64>,
    pub tx_state: Option<String>,
    pub count: Option<i32>,
}

pub(super) fn decompose_fault_action(action: &FaultAction) -> FaultActionCols {
    match action {
        FaultAction::Http {
            status,
            code,
            message,
            delay_ms,
        } => FaultActionCols {
            kind: "http",
            status: status.map(i32::from),
            code: *code,
            message: message.clone(),
            delay_ms: Some(i64::try_from(*delay_ms).unwrap_or(i64::MAX)),
            tx_state: None,
            count: None,
        },
        FaultAction::TxOutcome { state, error } => FaultActionCols {
            kind: "tx_outcome",
            status: None,
            code: None,
            message: error.clone(),
            delay_ms: None,
            tx_state: serde_json::to_value(state)
                .ok()
                .and_then(|v| v.as_str().map(ToString::to_string)),
            count: None,
        },
        FaultAction::TxStall { at_state } => FaultActionCols {
            kind: "tx_stall",
            status: None,
            code: None,
            message: None,
            delay_ms: None,
            tx_state: serde_json::to_value(at_state)
                .ok()
                .and_then(|v| v.as_str().map(ToString::to_string)),
            count: None,
        },
        FaultAction::AuthReject { message } => FaultActionCols {
            kind: "auth_reject",
            status: None,
            code: None,
            message: message.clone(),
            delay_ms: None,
            tx_state: None,
            count: None,
        },
        FaultAction::WebhookDrop => FaultActionCols {
            kind: "webhook_drop",
            status: None,
            code: None,
            message: None,
            delay_ms: None,
            tx_state: None,
            count: None,
        },
        FaultAction::WebhookDelay { delay_ms } => FaultActionCols {
            kind: "webhook_delay",
            status: None,
            code: None,
            message: None,
            delay_ms: Some(i64::try_from(*delay_ms).unwrap_or(i64::MAX)),
            tx_state: None,
            count: None,
        },
        FaultAction::WebhookDuplicate { count } => FaultActionCols {
            kind: "webhook_duplicate",
            status: None,
            code: None,
            message: None,
            delay_ms: None,
            tx_state: None,
            count: Some(i32::try_from(*count).unwrap_or(i32::MAX)),
        },
        FaultAction::WebhookBadSignature => FaultActionCols {
            kind: "webhook_bad_signature",
            status: None,
            code: None,
            message: None,
            delay_ms: None,
            tx_state: None,
            count: None,
        },
    }
}

impl<DB> SqlRepo<DB>
where
    DB: DbDialect,
    for<'q> DB::Arguments<'q>: sqlx::IntoArguments<'q, DB>,
    for<'c> &'c mut DB::Connection: sqlx::Executor<'c, Database = DB>,
    for<'c> &'c sqlx::Pool<DB>: sqlx::Executor<'c, Database = DB>,
    for<'a> String: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> &'a str: sqlx::Encode<'a, DB> + sqlx::Type<DB>,
    for<'a> Option<String>: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> Option<&'a str>: sqlx::Encode<'a, DB> + sqlx::Type<DB>,
    for<'a> bool: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> i32: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> Option<i32>: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> i64: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> Option<i64>: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> DateTime<Utc>: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> Option<DateTime<Utc>>: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> sqlx::types::Json<serde_json::Value>:
        sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> DB::Amount: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> Option<DB::Amount>: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    usize: sqlx::ColumnIndex<DB::Row>,
    for<'a> &'a str: sqlx::ColumnIndex<DB::Row>,
{
    pub(super) fn row_to_network(r: &DB::Row) -> NetworkRecord {
        NetworkRecord {
            id: NetworkId::new(r.get::<String, _>("id")),
            display_name: r.get("display_name"),
            family: r.get("family"),
            testnet: r.get("testnet"),
            caip2: r.get("caip2"),
            batch_contract_address: r.get("batch_contract_address"),
        }
    }

    pub(super) fn row_to_asset(r: &DB::Row) -> AssetRecord {
        AssetRecord {
            id: AssetId::new(r.get::<String, _>("id")),
            display_name: r.get("display_name"),
            symbol: r.get("symbol"),
            network: r.get("network"),
            decimals: r.get("decimals"),
            contract_address: r.get("contract_address"),
        }
    }

    pub(super) fn row_to_wallet(r: &DB::Row, networks: Vec<String>) -> WalletRow {
        WalletRow {
            vault_id: VaultId::new(r.get::<String, _>("vault_id")),
            id: WalletId::new(r.get::<String, _>("id")),
            display_name: r.get("display_name"),
            external: r.get("external"),
            archived: r.get("archived"),
            networks,
            created_at: r.get("created_at"),
        }
    }

    pub(super) fn row_to_address(r: &DB::Row) -> WalletAddressRow {
        WalletAddressRow {
            vault_id: VaultId::new(r.get::<String, _>("vault_id")),
            wallet_id: WalletId::new(r.get::<String, _>("wallet_id")),
            id: AddressId::new(r.get::<String, _>("id")),
            network: r.get("network"),
            address: r.get("address"),
            display_name: r.get("display_name"),
            created_at: r.get("created_at"),
        }
    }

    pub(super) fn row_to_balance(r: &DB::Row) -> BalanceRow {
        BalanceRow {
            vault_id: VaultId::new(r.get::<String, _>("vault_id")),
            wallet_id: WalletId::new(r.get::<String, _>("wallet_id")),
            address_id: AddressId::new(r.get::<String, _>("address_id")),
            asset_id: AssetId::new(r.get::<String, _>("asset_id")),
            amount: DB::decode_amount(r.get::<DB::Amount, _>("amount")),
            reserved: DB::decode_amount(r.get::<DB::Amount, _>("reserved")),
            frozen: DB::decode_amount(r.get::<DB::Amount, _>("frozen")),
            version: r.get("version"),
        }
    }

    pub(super) fn row_to_external_balance(r: &DB::Row) -> ExternalBalanceRow {
        ExternalBalanceRow {
            address: r.get("address"),
            asset_id: AssetId::new(r.get::<String, _>("asset_id")),
            amount: DB::decode_amount(r.get::<DB::Amount, _>("amount")),
            frozen: DB::decode_amount(r.get::<DB::Amount, _>("frozen")),
            version: r.get("version"),
        }
    }

    pub(super) fn row_to_utxo(r: &DB::Row) -> UtxoRow {
        let vout: i32 = r.get("vout");
        let confirmations: i32 = r.get("confirmations");
        UtxoRow {
            id: r.get("id"),
            vault_id: VaultId::new(r.get::<String, _>("vault_id")),
            wallet_id: WalletId::new(r.get::<String, _>("wallet_id")),
            address_id: AddressId::new(r.get::<String, _>("address_id")),
            network: r.get("network"),
            tx_hash: r.get("tx_hash"),
            vout: u32::try_from(vout).unwrap_or(0),
            value: DB::decode_amount(r.get::<DB::Amount, _>("value")),
            state: r.get("state"),
            script_type: r.get("script_type"),
            confirmations: u32::try_from(confirmations).unwrap_or(0),
            created_at: r.get("created_at"),
        }
    }

    pub(super) fn row_to_transaction(
        r: &DB::Row,
        destinations: Vec<(String, String)>,
    ) -> TransactionRow {
        TransactionRow {
            vault_id: VaultId::new(r.get::<String, _>("vault_id")),
            id: TransactionId::new(r.get::<String, _>("id")),
            request_id: r.get("request_id"),
            external_id: r.get("external_id"),
            direction: r.get("direction"),
            state: r.get("state"),
            sub_type: r.get("sub_type"),
            network: r.get("network"),
            asset_id: r.get::<Option<String>, _>("asset_id").map(AssetId::new),
            source_wallet_id: r
                .get::<Option<String>, _>("source_wallet_id")
                .map(WalletId::new),
            source_address_id: AddressId::new(r.get::<String, _>("source_address_id")),
            from_wallet: r.get("from_wallet"),
            to_wallet: r.get("to_wallet"),
            from_address: r.get("from_address"),
            to_address: r.get("to_address"),
            sponsor: r.get("sponsor"),
            tx_hash: r.get("tx_hash"),
            block_number: r.get("block_number"),
            spam: r.get("spam"),
            note: r.get("note"),
            error_message: r.get("error_message"),
            pending_approver: r.get("pending_approver"),
            reserved: r.get("reserved"),
            settled: r.get("settled"),
            destinations,
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
            version: r.get("version"),
        }
    }

    pub(super) fn row_to_delivery(r: &DB::Row) -> WebhookDelivery {
        let status_str: String = r.get("status");
        let http_status: Option<i32> = r.get("http_status");
        let attempts: i32 = r.get("attempts");
        let payload: sqlx::types::Json<serde_json::Value> = r.get("payload");
        WebhookDelivery {
            id: r.get("id"),
            webhook_id: r.get("webhook_id"),
            url: r.get("url"),
            vault_id: VaultId::new(r.get::<String, _>("vault_id")),
            event_type: r.get("event_type"),
            resource: r.get("resource"),
            status: serde_json::from_value(serde_json::Value::String(status_str))
                .unwrap_or(WebhookDeliveryStatus::Recorded),
            http_status: http_status.and_then(|v| u16::try_from(v).ok()),
            attempts: u32::try_from(attempts).unwrap_or(0),
            signature_header: r.get("signature_header"),
            payload: payload.0,
            error: r.get("error"),
            created_at: r.get("created_at"),
            delivered_at: r.get("delivered_at"),
        }
    }

    pub(super) fn row_to_fault(r: &DB::Row, event_types: Option<Vec<String>>) -> Option<FaultRule> {
        let kind: String = r.get("action_kind");
        let tx_state_opt: Option<String> = r.get("action_tx_state");
        let parse_state = |s: Option<String>| {
            s.and_then(|v| serde_json::from_value(serde_json::Value::String(v)).ok())
                .unwrap_or(utilars::wire::V2TransactionStateEnum::Failed)
        };
        let action = match kind.as_str() {
            "http" => FaultAction::Http {
                status: r
                    .get::<Option<i32>, _>("action_status")
                    .and_then(|v| u16::try_from(v).ok()),
                code: r.get("action_code"),
                message: r.get("action_message"),
                delay_ms: r
                    .get::<Option<i64>, _>("action_delay_ms")
                    .and_then(|v| u64::try_from(v).ok())
                    .unwrap_or(0),
            },
            "tx_outcome" => FaultAction::TxOutcome {
                state: parse_state(tx_state_opt),
                error: r.get("action_message"),
            },
            "tx_stall" => FaultAction::TxStall {
                at_state: parse_state(tx_state_opt),
            },
            "auth_reject" => FaultAction::AuthReject {
                message: r.get("action_message"),
            },
            "webhook_drop" => FaultAction::WebhookDrop,
            "webhook_delay" => FaultAction::WebhookDelay {
                delay_ms: r
                    .get::<Option<i64>, _>("action_delay_ms")
                    .and_then(|v| u64::try_from(v).ok())
                    .unwrap_or(0),
            },
            "webhook_duplicate" => FaultAction::WebhookDuplicate {
                count: r
                    .get::<Option<i32>, _>("action_count")
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(2),
            },
            "webhook_bad_signature" => FaultAction::WebhookBadSignature,
            _ => return None,
        };
        Some(FaultRule {
            id: r.get("id"),
            match_rule: FaultMatch {
                method: r.get("match_method"),
                path_pattern: r.get("match_path_pattern"),
                vault_id: r
                    .get::<Option<String>, _>("match_vault_id")
                    .map(VaultId::new),
                wallet_id: r
                    .get::<Option<String>, _>("match_wallet_id")
                    .map(WalletId::new),
                asset: r.get::<Option<String>, _>("match_asset").map(AssetId::new),
                destination_address: r.get("match_destination_address"),
                event_types,
            },
            action,
            remaining: r
                .get::<Option<i32>, _>("remaining")
                .and_then(|v| u32::try_from(v).ok()),
            hits: u64::try_from(r.get::<i64, _>("hits")).unwrap_or(0),
            created_at: r.get("created_at"),
        })
    }
}
