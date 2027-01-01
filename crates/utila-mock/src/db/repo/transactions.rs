//! Transaction, vote, idempotency, and vault-config queries on [`SqlRepo`].

use anyhow::Result;
use chrono::{DateTime, Utc};
use sqlx::Row as _;

use crate::config::RuntimeConfig;
use crate::db::repo::SqlRepo;
use crate::db::{DbDialect, TransactionRow};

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
    pub(super) async fn update_transaction_note_impl(
        &self,
        vault_id: &str,
        tx_id: &str,
        note: Option<&str>,
        updated_at: DateTime<Utc>,
    ) -> Result<bool> {
        let sql = DB::sql(
            "UPDATE transactions SET note = ?, updated_at = ?, version = version + 1 \
             WHERE vault_id = ? AND id = ?",
        );
        let res = sqlx::query::<DB>(&sql)
            .bind(note)
            .bind(updated_at)
            .bind(vault_id)
            .bind(tx_id)
            .execute(&self.pool)
            .await?;
        Ok(DB::rows_affected(&res) > 0)
    }

    pub(super) async fn get_transaction_impl(
        &self,
        vault_id: &str,
        tx_id: &str,
    ) -> Result<Option<TransactionRow>> {
        let sql = DB::sql(
            "SELECT vault_id, id, request_id, external_id, direction, state, sub_type, network, \
             asset_id, source_wallet_id, source_address_id, from_wallet, to_wallet, from_address, \
             to_address, sponsor, tx_hash, block_number, spam, note, error_message, \
             pending_approver, reserved, settled, created_at, updated_at, version \
             FROM transactions WHERE vault_id = ? AND id = ?",
        );
        let row = sqlx::query::<DB>(&sql)
            .bind(vault_id)
            .bind(tx_id)
            .fetch_optional(&self.pool)
            .await?;
        let Some(r) = row else {
            return Ok(None);
        };
        let dests = self
            .list_transaction_destinations_inner(vault_id, tx_id)
            .await?;
        Ok(Some(Self::row_to_transaction(&r, dests)))
    }

    pub(super) async fn list_transactions_impl(
        &self,
        vault_id: &str,
    ) -> Result<Vec<TransactionRow>> {
        let sql = DB::sql(
            "SELECT vault_id, id, request_id, external_id, direction, state, sub_type, network, \
             asset_id, source_wallet_id, source_address_id, from_wallet, to_wallet, from_address, \
             to_address, sponsor, tx_hash, block_number, spam, note, error_message, \
             pending_approver, reserved, settled, created_at, updated_at, version \
             FROM transactions WHERE vault_id = ? ORDER BY created_at DESC, id",
        );
        let rows = sqlx::query::<DB>(&sql)
            .bind(vault_id)
            .fetch_all(&self.pool)
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let tid: String = r.get("id");
            let dests = self
                .list_transaction_destinations_inner(vault_id, &tid)
                .await?;
            out.push(Self::row_to_transaction(r, dests));
        }
        Ok(out)
    }

    async fn list_transaction_destinations_inner(
        &self,
        vault_id: &str,
        tx_id: &str,
    ) -> Result<Vec<(String, String)>> {
        let sql = DB::sql(
            "SELECT destination, amount FROM transaction_destinations \
             WHERE vault_id = ? AND transaction_id = ? ORDER BY seq",
        );
        let rows = sqlx::query::<DB>(&sql)
            .bind(vault_id)
            .bind(tx_id)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                (
                    r.get("destination"),
                    DB::decode_amount(r.get::<DB::Amount, _>("amount")),
                )
            })
            .collect())
    }

    pub(super) async fn get_idempotency_impl(
        &self,
        vault_id: &str,
        request_id: &str,
    ) -> Result<Option<String>> {
        let sql = DB::sql(
            "SELECT transaction_id FROM idempotency_keys WHERE vault_id = ? AND request_id = ?",
        );
        let row = sqlx::query::<DB>(&sql)
            .bind(vault_id)
            .bind(request_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| r.get("transaction_id")))
    }

    pub(super) async fn record_vote_impl(
        &self,
        vault_id: &str,
        tx_id: &str,
        voter: &str,
        vote: &str,
        created_at: DateTime<Utc>,
    ) -> Result<u32> {
        let sql = DB::sql(
            "INSERT INTO transaction_votes (vault_id, transaction_id, voter, vote, created_at) \
             VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT(vault_id, transaction_id, voter) DO UPDATE SET vote = excluded.vote",
        );
        sqlx::query::<DB>(&sql)
            .bind(vault_id)
            .bind(tx_id)
            .bind(voter)
            .bind(vote)
            .bind(created_at)
            .execute(&self.pool)
            .await?;

        let count_sql = DB::sql(
            "SELECT COUNT(*) AS cnt FROM transaction_votes \
             WHERE vault_id = ? AND transaction_id = ? AND vote = 'APPROVE'",
        );
        let row = sqlx::query::<DB>(&count_sql)
            .bind(vault_id)
            .bind(tx_id)
            .fetch_one(&self.pool)
            .await?;
        let cnt: i64 = row.get("cnt");
        Ok(u32::try_from(cnt).unwrap_or(0))
    }

    pub(super) async fn get_vault_config_impl(
        &self,
        vault_id: &str,
    ) -> Result<Option<RuntimeConfig>> {
        let sql = DB::sql(
            "SELECT tx_mode, pause_at_state, tx_delay_ms, no_balance_check, approval_quorum, \
             auto_decline_asset, auto_decline_amount, auto_decline_frozen, aml_action \
             FROM vault_configs WHERE vault_id = ?",
        );
        let row = sqlx::query::<DB>(&sql)
            .bind(vault_id)
            .fetch_optional(&self.pool)
            .await?;
        let Some(r) = row else {
            return Ok(None);
        };
        let blocked_sql =
            DB::sql("SELECT address FROM vault_config_aml_blocked WHERE vault_id = ? ORDER BY seq");
        let blocked_rows = sqlx::query::<DB>(&blocked_sql)
            .bind(vault_id)
            .fetch_all(&self.pool)
            .await?;
        let blocked_addresses: Vec<String> = blocked_rows
            .into_iter()
            .map(|br| br.get("address"))
            .collect();

        let tx_mode_str: String = r.get("tx_mode");
        let pause_str: String = r.get("pause_at_state");
        let aml_action_str: String = r.get("aml_action");
        let auto_amt: Option<DB::Amount> = r.get("auto_decline_amount");
        let auto_frz: Option<DB::Amount> = r.get("auto_decline_frozen");
        let auto_decline_above = match (
            r.get::<Option<String>, _>("auto_decline_asset"),
            auto_amt.map(DB::decode_amount),
        ) {
            (Some(asset), Some(amount)) => Some(crate::config::AssetAmount {
                asset: asset.into(),
                amount,
                frozen: auto_frz.map(DB::decode_amount),
            }),
            _ => None,
        };
        Ok(Some(RuntimeConfig {
            vault_id: Some(vault_id.into()),
            tx_mode: serde_json::from_value(serde_json::Value::String(tx_mode_str))
                .unwrap_or(crate::config::TxMode::Auto),
            pause_at_state: serde_json::from_value(serde_json::Value::String(pause_str))
                .unwrap_or(utilars::wire::V2TransactionStateEnum::AwaitingApproval),
            tx_delay_ms: u64::try_from(r.get::<i64, _>("tx_delay_ms")).unwrap_or(0),
            no_balance_check: r.get("no_balance_check"),
            approval_quorum: u32::try_from(r.get::<i32, _>("approval_quorum")).unwrap_or(1),
            auto_decline_above,
            aml_rules: crate::config::AmlRules {
                blocked_addresses,
                action: serde_json::from_value(serde_json::Value::String(aml_action_str))
                    .unwrap_or(crate::config::AmlAction::Deny),
            },
        }))
    }

    pub(super) async fn put_vault_config_impl(
        &self,
        vault_id: &str,
        cfg: &RuntimeConfig,
    ) -> Result<()> {
        let mut db_tx = self.pool.begin().await?;
        let tx_mode = serde_json::to_value(cfg.tx_mode)?
            .as_str()
            .unwrap_or("auto")
            .to_string();
        let pause_at_state = serde_json::to_value(cfg.pause_at_state)?
            .as_str()
            .unwrap_or("AWAITING_APPROVAL")
            .to_string();
        let aml_action = serde_json::to_value(cfg.aml_rules.action)?
            .as_str()
            .unwrap_or("DENY")
            .to_string();

        let sql = DB::sql(
            "INSERT INTO vault_configs (\
             vault_id, tx_mode, pause_at_state, tx_delay_ms, no_balance_check, approval_quorum, \
             auto_decline_asset, auto_decline_amount, auto_decline_frozen, aml_action\
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(vault_id) DO UPDATE SET \
             tx_mode = excluded.tx_mode, pause_at_state = excluded.pause_at_state, \
             tx_delay_ms = excluded.tx_delay_ms, no_balance_check = excluded.no_balance_check, \
             approval_quorum = excluded.approval_quorum, \
             auto_decline_asset = excluded.auto_decline_asset, \
             auto_decline_amount = excluded.auto_decline_amount, \
             auto_decline_frozen = excluded.auto_decline_frozen, \
             aml_action = excluded.aml_action",
        );
        sqlx::query::<DB>(&sql)
            .bind(vault_id)
            .bind(tx_mode)
            .bind(pause_at_state)
            .bind(i64::try_from(cfg.tx_delay_ms).unwrap_or(i64::MAX))
            .bind(cfg.no_balance_check)
            .bind(i32::try_from(cfg.approval_quorum).unwrap_or(i32::MAX))
            .bind(cfg.auto_decline_above.as_ref().map(|a| a.asset.as_str()))
            .bind(
                cfg.auto_decline_above
                    .as_ref()
                    .map(|a| DB::encode_amount(&a.amount)),
            )
            .bind(
                cfg.auto_decline_above
                    .as_ref()
                    .and_then(|a| a.frozen.as_deref())
                    .map(DB::encode_amount),
            )
            .bind(aml_action)
            .execute(&mut *db_tx)
            .await?;

        let del_sql = DB::sql("DELETE FROM vault_config_aml_blocked WHERE vault_id = ?");
        sqlx::query::<DB>(&del_sql)
            .bind(vault_id)
            .execute(&mut *db_tx)
            .await?;
        let ins_sql = DB::sql(
            "INSERT INTO vault_config_aml_blocked (vault_id, seq, address) VALUES (?, ?, ?)",
        );
        for (seq, addr) in cfg.aml_rules.blocked_addresses.iter().enumerate() {
            sqlx::query::<DB>(&ins_sql)
                .bind(vault_id)
                .bind(i32::try_from(seq).unwrap_or(0))
                .bind(addr.as_str())
                .execute(&mut *db_tx)
                .await?;
        }
        db_tx.commit().await?;
        Ok(())
    }
}
