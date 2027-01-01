//! Generic ACID SQL transaction implementation (`SqlTx`) over [`DbDialect`].

use anyhow::Result;
use chrono::{DateTime, Utc};
use sqlx::Row as _;

use crate::db::catalog::bare_asset_id;
use crate::db::repo::{RepoTx, SqlRepo};
use crate::db::{
    BalanceRow, BoxFut, DbDialect, ExternalBalanceRow, TransactionRow, WalletAddressRow,
};

pub(super) struct SqlTx<'a, DB: sqlx::Database> {
    pub tx: sqlx::Transaction<'a, DB>,
}

impl<'t, DB> RepoTx for SqlTx<'t, DB>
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
    't: 'static,
{
    fn commit(self: Box<Self>) -> BoxFut<'static, Result<()>> {
        Box::pin(async move {
            self.tx.commit().await?;
            Ok(())
        })
    }

    fn rollback(self: Box<Self>) -> BoxFut<'static, Result<()>> {
        Box::pin(async move {
            self.tx.rollback().await?;
            Ok(())
        })
    }

    fn get_balance<'a>(
        &'a mut self,
        vault_id: &'a str,
        wallet_id: &'a str,
        address_id: &'a str,
        asset_id: &'a str,
    ) -> BoxFut<'a, Result<Option<BalanceRow>>> {
        Box::pin(async move {
            let sql = DB::sql(
                "SELECT vault_id, wallet_id, address_id, asset_id, amount, reserved, frozen, version \
                 FROM balances WHERE vault_id = ? AND wallet_id = ? AND address_id = ? AND asset_id = ?",
            );
            let row = sqlx::query::<DB>(&sql)
                .bind(vault_id)
                .bind(wallet_id)
                .bind(address_id)
                .bind(bare_asset_id(asset_id))
                .fetch_optional(&mut *self.tx)
                .await?;
            Ok(row.as_ref().map(SqlRepo::<DB>::row_to_balance))
        })
    }

    fn cas_balance<'a>(
        &'a mut self,
        b: &'a BalanceRow,
        expected_version: Option<i64>,
    ) -> BoxFut<'a, Result<bool>> {
        Box::pin(async move {
            let affected = match expected_version {
                None => {
                    let sql = DB::sql(
                        "INSERT INTO balances (vault_id, wallet_id, address_id, asset_id, amount, reserved, frozen, version) \
                         VALUES (?, ?, ?, ?, ?, ?, ?, 1) \
                         ON CONFLICT(vault_id, wallet_id, address_id, asset_id) DO NOTHING",
                    );
                    let res = sqlx::query::<DB>(&sql)
                        .bind(b.vault_id.as_str())
                        .bind(b.wallet_id.as_str())
                        .bind(b.address_id.as_str())
                        .bind(bare_asset_id(&b.asset_id))
                        .bind(DB::encode_amount(&b.amount))
                        .bind(DB::encode_amount(&b.reserved))
                        .bind(DB::encode_amount(&b.frozen))
                        .execute(&mut *self.tx)
                        .await?;
                    DB::rows_affected(&res)
                }
                Some(ver) => {
                    let sql = DB::sql(
                        "UPDATE balances SET amount = ?, reserved = ?, frozen = ?, version = version + 1 \
                         WHERE vault_id = ? AND wallet_id = ? AND address_id = ? AND asset_id = ? AND version = ?",
                    );
                    let res = sqlx::query::<DB>(&sql)
                        .bind(DB::encode_amount(&b.amount))
                        .bind(DB::encode_amount(&b.reserved))
                        .bind(DB::encode_amount(&b.frozen))
                        .bind(b.vault_id.as_str())
                        .bind(b.wallet_id.as_str())
                        .bind(b.address_id.as_str())
                        .bind(bare_asset_id(&b.asset_id))
                        .bind(ver)
                        .execute(&mut *self.tx)
                        .await?;
                    DB::rows_affected(&res)
                }
            };
            Ok(affected > 0)
        })
    }

    fn get_external_balance<'a>(
        &'a mut self,
        address: &'a str,
        asset_id: &'a str,
    ) -> BoxFut<'a, Result<Option<ExternalBalanceRow>>> {
        Box::pin(async move {
            let sql = DB::sql(
                "SELECT address, asset_id, amount, frozen, version \
                 FROM external_balances WHERE LOWER(address) = LOWER(?) AND asset_id = ?",
            );
            let row = sqlx::query::<DB>(&sql)
                .bind(address)
                .bind(bare_asset_id(asset_id))
                .fetch_optional(&mut *self.tx)
                .await?;
            Ok(row.as_ref().map(SqlRepo::<DB>::row_to_external_balance))
        })
    }

    fn cas_external_balance<'a>(
        &'a mut self,
        b: &'a ExternalBalanceRow,
        expected_version: Option<i64>,
    ) -> BoxFut<'a, Result<bool>> {
        Box::pin(async move {
            let affected = match expected_version {
                None => {
                    let sql = DB::sql(
                        "INSERT INTO external_balances (address, asset_id, amount, frozen, version) \
                         VALUES (?, ?, ?, ?, 1) ON CONFLICT(address, asset_id) DO NOTHING",
                    );
                    let res = sqlx::query::<DB>(&sql)
                        .bind(b.address.as_str())
                        .bind(bare_asset_id(&b.asset_id))
                        .bind(DB::encode_amount(&b.amount))
                        .bind(DB::encode_amount(&b.frozen))
                        .execute(&mut *self.tx)
                        .await?;
                    DB::rows_affected(&res)
                }
                Some(ver) => {
                    let sql = DB::sql(
                        "UPDATE external_balances SET amount = ?, frozen = ?, version = version + 1 \
                         WHERE address = ? AND asset_id = ? AND version = ?",
                    );
                    let res = sqlx::query::<DB>(&sql)
                        .bind(DB::encode_amount(&b.amount))
                        .bind(DB::encode_amount(&b.frozen))
                        .bind(b.address.as_str())
                        .bind(bare_asset_id(&b.asset_id))
                        .bind(ver)
                        .execute(&mut *self.tx)
                        .await?;
                    DB::rows_affected(&res)
                }
            };
            Ok(affected > 0)
        })
    }

    fn insert_transaction<'a>(&'a mut self, tx: &'a TransactionRow) -> BoxFut<'a, Result<()>> {
        Box::pin(async move {
            let sql = DB::sql(
                "INSERT INTO transactions (\
                 vault_id, id, request_id, external_id, direction, state, sub_type, network, asset_id, \
                 source_wallet_id, source_address_id, from_wallet, to_wallet, from_address, to_address, \
                 sponsor, tx_hash, block_number, spam, note, error_message, pending_approver, \
                 reserved, settled, created_at, updated_at, version\
                 ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1)",
            );
            sqlx::query::<DB>(&sql)
                .bind(tx.vault_id.as_str())
                .bind(tx.id.as_str())
                .bind(tx.request_id.as_deref())
                .bind(tx.external_id.as_deref())
                .bind(tx.direction.as_str())
                .bind(tx.state.as_str())
                .bind(tx.sub_type.as_str())
                .bind(tx.network.as_deref())
                .bind(tx.asset_id.as_deref())
                .bind(tx.source_wallet_id.as_deref())
                .bind(tx.source_address_id.as_str())
                .bind(tx.from_wallet.as_deref())
                .bind(tx.to_wallet.as_deref())
                .bind(tx.from_address.as_deref())
                .bind(tx.to_address.as_deref())
                .bind(tx.sponsor.as_deref())
                .bind(tx.tx_hash.as_deref())
                .bind(tx.block_number.as_deref())
                .bind(tx.spam)
                .bind(tx.note.as_deref())
                .bind(tx.error_message.as_deref())
                .bind(tx.pending_approver.as_deref())
                .bind(tx.reserved)
                .bind(tx.settled)
                .bind(tx.created_at)
                .bind(tx.updated_at)
                .execute(&mut *self.tx)
                .await?;

            let dest_sql = DB::sql(
                "INSERT INTO transaction_destinations (vault_id, transaction_id, seq, destination, amount) \
                 VALUES (?, ?, ?, ?, ?)",
            );
            for (seq, (dest, amt)) in tx.destinations.iter().enumerate() {
                sqlx::query::<DB>(&dest_sql)
                    .bind(tx.vault_id.as_str())
                    .bind(tx.id.as_str())
                    .bind(i32::try_from(seq).unwrap_or(0))
                    .bind(dest.as_str())
                    .bind(DB::encode_amount(amt))
                    .execute(&mut *self.tx)
                    .await?;
            }
            Ok(())
        })
    }

    fn cas_transaction<'a>(
        &'a mut self,
        tx: &'a TransactionRow,
        expected_version: i64,
    ) -> BoxFut<'a, Result<bool>> {
        Box::pin(async move {
            let sql = DB::sql(
                "UPDATE transactions SET state = ?, tx_hash = ?, block_number = ?, note = ?, \
                 error_message = ?, pending_approver = ?, reserved = ?, settled = ?, updated_at = ?, \
                 version = version + 1 WHERE vault_id = ? AND id = ? AND version = ?",
            );
            let res = sqlx::query::<DB>(&sql)
                .bind(tx.state.as_str())
                .bind(tx.tx_hash.as_deref())
                .bind(tx.block_number.as_deref())
                .bind(tx.note.as_deref())
                .bind(tx.error_message.as_deref())
                .bind(tx.pending_approver.as_deref())
                .bind(tx.reserved)
                .bind(tx.settled)
                .bind(tx.updated_at)
                .bind(tx.vault_id.as_str())
                .bind(tx.id.as_str())
                .bind(expected_version)
                .execute(&mut *self.tx)
                .await?;
            Ok(DB::rows_affected(&res) > 0)
        })
    }

    fn get_transaction<'a>(
        &'a mut self,
        vault_id: &'a str,
        tx_id: &'a str,
    ) -> BoxFut<'a, Result<Option<TransactionRow>>> {
        Box::pin(async move {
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
                .fetch_optional(&mut *self.tx)
                .await?;
            let Some(r) = row else {
                return Ok(None);
            };
            let dest_sql = DB::sql(
                "SELECT destination, amount FROM transaction_destinations \
                 WHERE vault_id = ? AND transaction_id = ? ORDER BY seq",
            );
            let dest_rows = sqlx::query::<DB>(&dest_sql)
                .bind(vault_id)
                .bind(tx_id)
                .fetch_all(&mut *self.tx)
                .await?;
            let dests = dest_rows
                .into_iter()
                .map(|dr| {
                    (
                        dr.get("destination"),
                        DB::decode_amount(dr.get::<DB::Amount, _>("amount")),
                    )
                })
                .collect();
            Ok(Some(SqlRepo::<DB>::row_to_transaction(&r, dests)))
        })
    }

    fn claim_idempotency<'a>(
        &'a mut self,
        vault_id: &'a str,
        request_id: &'a str,
        tx_id: &'a str,
        created_at: DateTime<Utc>,
    ) -> BoxFut<'a, Result<bool>> {
        Box::pin(async move {
            let sql = DB::sql(
                "INSERT INTO idempotency_keys (vault_id, request_id, transaction_id, created_at) \
                 VALUES (?, ?, ?, ?) ON CONFLICT(vault_id, request_id) DO NOTHING",
            );
            let res = sqlx::query::<DB>(&sql)
                .bind(vault_id)
                .bind(request_id)
                .bind(tx_id)
                .bind(created_at)
                .execute(&mut *self.tx)
                .await?;
            Ok(DB::rows_affected(&res) > 0)
        })
    }

    fn find_address_by_value<'a>(
        &'a mut self,
        address: &'a str,
    ) -> BoxFut<'a, Result<Option<WalletAddressRow>>> {
        Box::pin(async move {
            let sql = DB::sql(
                "SELECT vault_id, wallet_id, id, network, address, display_name, created_at \
                 FROM wallet_addresses WHERE LOWER(address) = LOWER(?) LIMIT 1",
            );
            let row = sqlx::query::<DB>(&sql)
                .bind(address)
                .fetch_optional(&mut *self.tx)
                .await?;
            Ok(row.as_ref().map(SqlRepo::<DB>::row_to_address))
        })
    }
}
