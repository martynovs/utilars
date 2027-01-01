//! Catalog, vault, wallet, address, balance, UTXO, and external balance queries on [`SqlRepo`].

use anyhow::Result;
use chrono::{DateTime, Utc};
use sqlx::Row as _;
use utilars::VaultId;

use crate::db::catalog::{bare_asset_id, bare_network_id, AssetRecord, NetworkRecord};
use crate::db::repo::SqlRepo;
use crate::db::{
    BalanceRow, DbDialect, ExternalBalanceRow, UtxoRow, VaultRow, WalletAddressRow, WalletRow,
};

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
    pub(super) async fn upsert_network_impl(&self, net: &NetworkRecord) -> Result<()> {
        let sql = DB::sql(
            "INSERT INTO networks (id, display_name, family, testnet, caip2, batch_contract_address) \
             VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET \
             display_name = excluded.display_name, family = excluded.family, \
             testnet = excluded.testnet, caip2 = excluded.caip2, \
             batch_contract_address = excluded.batch_contract_address",
        );
        sqlx::query::<DB>(&sql)
            .bind(bare_network_id(&net.id))
            .bind(net.display_name.as_str())
            .bind(net.family.as_str())
            .bind(net.testnet)
            .bind(net.caip2.as_deref())
            .bind(net.batch_contract_address.as_deref())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub(super) async fn list_networks_impl(&self) -> Result<Vec<NetworkRecord>> {
        let rows = sqlx::query::<DB>(
            "SELECT id, display_name, family, testnet, caip2, batch_contract_address \
             FROM networks ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(Self::row_to_network).collect())
    }

    pub(super) async fn get_network_impl(&self, id: &str) -> Result<Option<NetworkRecord>> {
        let sql = DB::sql(
            "SELECT id, display_name, family, testnet, caip2, batch_contract_address \
             FROM networks WHERE id = ?",
        );
        let row = sqlx::query::<DB>(&sql)
            .bind(bare_network_id(id))
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(Self::row_to_network))
    }

    pub(super) async fn upsert_asset_impl(&self, asset: &AssetRecord) -> Result<()> {
        let sql = DB::sql(
            "INSERT INTO assets (id, display_name, symbol, network, decimals, contract_address) \
             VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET \
             display_name = excluded.display_name, symbol = excluded.symbol, \
             network = excluded.network, decimals = excluded.decimals, \
             contract_address = excluded.contract_address",
        );
        sqlx::query::<DB>(&sql)
            .bind(bare_asset_id(&asset.id))
            .bind(asset.display_name.as_str())
            .bind(asset.symbol.as_str())
            .bind(asset.network.as_str())
            .bind(asset.decimals)
            .bind(asset.contract_address.as_deref())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub(super) async fn get_asset_impl(&self, id: &str) -> Result<Option<AssetRecord>> {
        let sql = DB::sql(
            "SELECT id, display_name, symbol, network, decimals, contract_address \
             FROM assets WHERE id = ?",
        );
        let row = sqlx::query::<DB>(&sql)
            .bind(bare_asset_id(id))
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(Self::row_to_asset))
    }

    pub(super) async fn upsert_vault_impl(&self, vault: &VaultRow) -> Result<()> {
        let sql = DB::sql(
            "INSERT INTO vaults (id, display_name, created_at) VALUES (?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET display_name = excluded.display_name",
        );
        sqlx::query::<DB>(&sql)
            .bind(vault.id.as_str())
            .bind(vault.display_name.as_str())
            .bind(vault.created_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub(super) async fn list_vaults_impl(&self) -> Result<Vec<VaultRow>> {
        let rows = sqlx::query::<DB>("SELECT id, display_name, created_at FROM vaults ORDER BY id")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| VaultRow {
                id: VaultId::new(r.get::<String, _>("id")),
                display_name: r.get("display_name"),
                created_at: r.get("created_at"),
            })
            .collect())
    }

    pub(super) async fn get_vault_impl(&self, id: &str) -> Result<Option<VaultRow>> {
        let sql = DB::sql("SELECT id, display_name, created_at FROM vaults WHERE id = ?");
        let row = sqlx::query::<DB>(&sql)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| VaultRow {
            id: VaultId::new(r.get::<String, _>("id")),
            display_name: r.get("display_name"),
            created_at: r.get("created_at"),
        }))
    }

    pub(super) async fn upsert_wallet_impl(&self, w: &WalletRow) -> Result<()> {
        let mut db_tx = self.pool.begin().await?;
        let sql = DB::sql(
            "INSERT INTO wallets (vault_id, id, display_name, external, archived, created_at) \
             VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT(vault_id, id) DO UPDATE SET \
             display_name = excluded.display_name, external = excluded.external, \
             archived = excluded.archived",
        );
        sqlx::query::<DB>(&sql)
            .bind(w.vault_id.as_str())
            .bind(w.id.as_str())
            .bind(w.display_name.as_str())
            .bind(w.external)
            .bind(w.archived)
            .bind(w.created_at)
            .execute(&mut *db_tx)
            .await?;

        let del_sql = DB::sql("DELETE FROM wallet_networks WHERE vault_id = ? AND wallet_id = ?");
        sqlx::query::<DB>(&del_sql)
            .bind(w.vault_id.as_str())
            .bind(w.id.as_str())
            .execute(&mut *db_tx)
            .await?;

        let ins_sql = DB::sql(
            "INSERT INTO wallet_networks (vault_id, wallet_id, seq, network) VALUES (?, ?, ?, ?)",
        );
        for (seq, net) in w.networks.iter().enumerate() {
            sqlx::query::<DB>(&ins_sql)
                .bind(w.vault_id.as_str())
                .bind(w.id.as_str())
                .bind(i32::try_from(seq).unwrap_or(0))
                .bind(net.as_str())
                .execute(&mut *db_tx)
                .await?;
        }
        db_tx.commit().await?;
        Ok(())
    }

    pub(super) async fn get_wallet_impl(
        &self,
        vault_id: &str,
        wallet_id: &str,
    ) -> Result<Option<WalletRow>> {
        let sql = DB::sql(
            "SELECT vault_id, id, display_name, external, archived, created_at \
             FROM wallets WHERE vault_id = ? AND id = ?",
        );
        let row = sqlx::query::<DB>(&sql)
            .bind(vault_id)
            .bind(wallet_id)
            .fetch_optional(&self.pool)
            .await?;
        let Some(r) = row else {
            return Ok(None);
        };
        let networks = self.list_wallet_networks_inner(vault_id, wallet_id).await?;
        Ok(Some(Self::row_to_wallet(&r, networks)))
    }

    pub(super) async fn list_wallets_impl(&self, vault_id: &str) -> Result<Vec<WalletRow>> {
        let sql = DB::sql(
            "SELECT vault_id, id, display_name, external, archived, created_at \
             FROM wallets WHERE vault_id = ? ORDER BY id",
        );
        let rows = sqlx::query::<DB>(&sql)
            .bind(vault_id)
            .fetch_all(&self.pool)
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let wid: String = r.get("id");
            let networks = self.list_wallet_networks_inner(vault_id, &wid).await?;
            out.push(Self::row_to_wallet(r, networks));
        }
        Ok(out)
    }

    async fn list_wallet_networks_inner(
        &self,
        vault_id: &str,
        wallet_id: &str,
    ) -> Result<Vec<String>> {
        let sql = DB::sql(
            "SELECT network FROM wallet_networks WHERE vault_id = ? AND wallet_id = ? ORDER BY seq",
        );
        let rows = sqlx::query::<DB>(&sql)
            .bind(vault_id)
            .bind(wallet_id)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(|r| r.get("network")).collect())
    }

    pub(super) async fn set_wallet_archived_impl(
        &self,
        vault_id: &str,
        wallet_id: &str,
        archived: bool,
    ) -> Result<bool> {
        let sql = DB::sql("UPDATE wallets SET archived = ? WHERE vault_id = ? AND id = ?");
        let res = sqlx::query::<DB>(&sql)
            .bind(archived)
            .bind(vault_id)
            .bind(wallet_id)
            .execute(&self.pool)
            .await?;
        Ok(DB::rows_affected(&res) > 0)
    }

    pub(super) async fn upsert_address_impl(&self, a: &WalletAddressRow) -> Result<()> {
        let sql = DB::sql(
            "INSERT INTO wallet_addresses (vault_id, wallet_id, id, network, address, display_name, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(vault_id, wallet_id, id) DO UPDATE SET \
             network = excluded.network, address = excluded.address, display_name = excluded.display_name",
        );
        sqlx::query::<DB>(&sql)
            .bind(a.vault_id.as_str())
            .bind(a.wallet_id.as_str())
            .bind(a.id.as_str())
            .bind(a.network.as_str())
            .bind(a.address.as_str())
            .bind(a.display_name.as_str())
            .bind(a.created_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub(super) async fn get_address_impl(
        &self,
        vault_id: &str,
        wallet_id: &str,
        address_id: &str,
    ) -> Result<Option<WalletAddressRow>> {
        let sql = DB::sql(
            "SELECT vault_id, wallet_id, id, network, address, display_name, created_at \
             FROM wallet_addresses WHERE vault_id = ? AND wallet_id = ? AND id = ?",
        );
        let row = sqlx::query::<DB>(&sql)
            .bind(vault_id)
            .bind(wallet_id)
            .bind(address_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(Self::row_to_address))
    }

    pub(super) async fn list_addresses_impl(
        &self,
        vault_id: &str,
        wallet_id: &str,
    ) -> Result<Vec<WalletAddressRow>> {
        let rows = if wallet_id == "-" {
            let sql = DB::sql(
                "SELECT vault_id, wallet_id, id, network, address, display_name, created_at \
                 FROM wallet_addresses WHERE vault_id = ? ORDER BY wallet_id, id",
            );
            sqlx::query::<DB>(&sql)
                .bind(vault_id)
                .fetch_all(&self.pool)
                .await?
        } else {
            let sql = DB::sql(
                "SELECT vault_id, wallet_id, id, network, address, display_name, created_at \
                 FROM wallet_addresses WHERE vault_id = ? AND wallet_id = ? ORDER BY id",
            );
            sqlx::query::<DB>(&sql)
                .bind(vault_id)
                .bind(wallet_id)
                .fetch_all(&self.pool)
                .await?
        };
        Ok(rows.iter().map(Self::row_to_address).collect())
    }

    pub(super) async fn find_address_by_value_impl(
        &self,
        addr: &str,
    ) -> Result<Option<WalletAddressRow>> {
        let sql = DB::sql(
            "SELECT vault_id, wallet_id, id, network, address, display_name, created_at \
             FROM wallet_addresses WHERE LOWER(address) = LOWER(?) LIMIT 1",
        );
        let row = sqlx::query::<DB>(&sql)
            .bind(addr)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(Self::row_to_address))
    }

    pub(super) async fn get_balance_impl(
        &self,
        vault_id: &str,
        wallet_id: &str,
        address_id: &str,
        asset_id: &str,
    ) -> Result<Option<BalanceRow>> {
        let sql = DB::sql(
            "SELECT vault_id, wallet_id, address_id, asset_id, amount, reserved, frozen, version \
             FROM balances WHERE vault_id = ? AND wallet_id = ? AND address_id = ? AND asset_id = ?",
        );
        let row = sqlx::query::<DB>(&sql)
            .bind(vault_id)
            .bind(wallet_id)
            .bind(address_id)
            .bind(bare_asset_id(asset_id))
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(Self::row_to_balance))
    }

    pub(super) async fn list_balances_impl(
        &self,
        vault_id: &str,
        wallet_id: Option<&str>,
        address_id: Option<&str>,
    ) -> Result<Vec<BalanceRow>> {
        let rows = match (wallet_id, address_id) {
            (Some(w), Some(a)) => {
                let sql = DB::sql(
                    "SELECT vault_id, wallet_id, address_id, asset_id, amount, reserved, frozen, version \
                     FROM balances WHERE vault_id = ? AND wallet_id = ? AND address_id = ? ORDER BY asset_id",
                );
                sqlx::query::<DB>(&sql)
                    .bind(vault_id)
                    .bind(w)
                    .bind(a)
                    .fetch_all(&self.pool)
                    .await?
            }
            (Some(w), None) => {
                let sql = DB::sql(
                    "SELECT vault_id, wallet_id, address_id, asset_id, amount, reserved, frozen, version \
                     FROM balances WHERE vault_id = ? AND wallet_id = ? ORDER BY asset_id",
                );
                sqlx::query::<DB>(&sql)
                    .bind(vault_id)
                    .bind(w)
                    .fetch_all(&self.pool)
                    .await?
            }
            (None, Some(a)) => {
                let sql = DB::sql(
                    "SELECT vault_id, wallet_id, address_id, asset_id, amount, reserved, frozen, version \
                     FROM balances WHERE vault_id = ? AND address_id = ? ORDER BY wallet_id, asset_id",
                );
                sqlx::query::<DB>(&sql)
                    .bind(vault_id)
                    .bind(a)
                    .fetch_all(&self.pool)
                    .await?
            }
            (None, None) => {
                let sql = DB::sql(
                    "SELECT vault_id, wallet_id, address_id, asset_id, amount, reserved, frozen, version \
                     FROM balances WHERE vault_id = ? ORDER BY wallet_id, asset_id",
                );
                sqlx::query::<DB>(&sql)
                    .bind(vault_id)
                    .fetch_all(&self.pool)
                    .await?
            }
        };
        Ok(rows.iter().map(Self::row_to_balance).collect())
    }

    pub(super) async fn insert_utxo_impl(&self, u: &UtxoRow) -> Result<()> {
        let sql = DB::sql(
            "INSERT INTO utxos (id, vault_id, wallet_id, address_id, network, tx_hash, vout, value, state, script_type, confirmations, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        );
        sqlx::query::<DB>(&sql)
            .bind(u.id.as_str())
            .bind(u.vault_id.as_str())
            .bind(u.wallet_id.as_str())
            .bind(u.address_id.as_str())
            .bind(u.network.as_str())
            .bind(u.tx_hash.as_str())
            .bind(i32::try_from(u.vout).unwrap_or(0))
            .bind(DB::encode_amount(&u.value))
            .bind(u.state.as_str())
            .bind(u.script_type.as_deref())
            .bind(i32::try_from(u.confirmations).unwrap_or(0))
            .bind(u.created_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub(super) async fn list_utxos_impl(
        &self,
        vault_id: &str,
        wallet_id: Option<&str>,
    ) -> Result<Vec<UtxoRow>> {
        let rows = if let Some(w) = wallet_id {
            let sql = DB::sql(
                "SELECT id, vault_id, wallet_id, address_id, network, tx_hash, vout, value, state, script_type, confirmations, created_at \
                 FROM utxos WHERE vault_id = ? AND wallet_id = ? ORDER BY id",
            );
            sqlx::query::<DB>(&sql)
                .bind(vault_id)
                .bind(w)
                .fetch_all(&self.pool)
                .await?
        } else {
            let sql = DB::sql(
                "SELECT id, vault_id, wallet_id, address_id, network, tx_hash, vout, value, state, script_type, confirmations, created_at \
                 FROM utxos WHERE vault_id = ? ORDER BY id",
            );
            sqlx::query::<DB>(&sql)
                .bind(vault_id)
                .fetch_all(&self.pool)
                .await?
        };
        Ok(rows.iter().map(Self::row_to_utxo).collect())
    }

    pub(super) async fn get_external_balance_impl(
        &self,
        address: &str,
        asset_id: &str,
    ) -> Result<Option<ExternalBalanceRow>> {
        let sql = DB::sql(
            "SELECT address, asset_id, amount, frozen, version \
             FROM external_balances WHERE LOWER(address) = LOWER(?) AND asset_id = ?",
        );
        let row = sqlx::query::<DB>(&sql)
            .bind(address)
            .bind(bare_asset_id(asset_id))
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(Self::row_to_external_balance))
    }

    pub(super) async fn list_external_balances_impl(
        &self,
        address: &str,
    ) -> Result<Vec<ExternalBalanceRow>> {
        let sql = DB::sql(
            "SELECT address, asset_id, amount, frozen, version \
             FROM external_balances WHERE LOWER(address) = LOWER(?) ORDER BY asset_id",
        );
        let rows = sqlx::query::<DB>(&sql)
            .bind(address)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.iter().map(Self::row_to_external_balance).collect())
    }
}
