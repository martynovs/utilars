//! Storage repository traits (`Repo`, `RepoTx`), `SqlRepo` dispatch, and `Store` facade.

use anyhow::Result;
use chrono::{DateTime, Utc};

use crate::config::RuntimeConfig;
use crate::db::catalog::{AssetRecord, NetworkRecord};
use crate::db::repo::tx::SqlTx;
use crate::db::{
    BalanceRow, BoxFut, DbDialect, DbTx, ExternalBalanceRow, Store, TransactionRow, UtxoRow,
    VaultRow, WalletAddressRow, WalletRow,
};
use crate::faults::FaultRule;
use crate::webhooks::{WebhookDelivery, WebhookTarget};

/// Object-safe transaction operations implemented once generically by [`SqlTx`].
pub(crate) trait RepoTx: Send {
    fn commit(self: Box<Self>) -> BoxFut<'static, Result<()>>;
    fn rollback(self: Box<Self>) -> BoxFut<'static, Result<()>>;

    fn get_balance<'a>(
        &'a mut self,
        vault_id: &'a str,
        wallet_id: &'a str,
        address_id: &'a str,
        asset_id: &'a str,
    ) -> BoxFut<'a, Result<Option<BalanceRow>>>;

    fn cas_balance<'a>(
        &'a mut self,
        b: &'a BalanceRow,
        expected_version: Option<i64>,
    ) -> BoxFut<'a, Result<bool>>;

    fn get_external_balance<'a>(
        &'a mut self,
        address: &'a str,
        asset_id: &'a str,
    ) -> BoxFut<'a, Result<Option<ExternalBalanceRow>>>;

    fn cas_external_balance<'a>(
        &'a mut self,
        b: &'a ExternalBalanceRow,
        expected_version: Option<i64>,
    ) -> BoxFut<'a, Result<bool>>;

    fn insert_transaction<'a>(&'a mut self, tx: &'a TransactionRow) -> BoxFut<'a, Result<()>>;

    fn cas_transaction<'a>(
        &'a mut self,
        tx: &'a TransactionRow,
        expected_version: i64,
    ) -> BoxFut<'a, Result<bool>>;

    fn get_transaction<'a>(
        &'a mut self,
        vault_id: &'a str,
        tx_id: &'a str,
    ) -> BoxFut<'a, Result<Option<TransactionRow>>>;

    fn claim_idempotency<'a>(
        &'a mut self,
        vault_id: &'a str,
        request_id: &'a str,
        tx_id: &'a str,
        created_at: DateTime<Utc>,
    ) -> BoxFut<'a, Result<bool>>;

    fn find_address_by_value<'a>(
        &'a mut self,
        address: &'a str,
    ) -> BoxFut<'a, Result<Option<WalletAddressRow>>>;
}

/// Object-safe repository operations implemented once generically by [`SqlRepo`].
pub(crate) trait Repo: Send + Sync {
    fn begin(&self) -> BoxFut<'_, Result<DbTx<'_>>>;
    fn reset_tables(&self) -> BoxFut<'_, Result<()>>;

    fn upsert_network<'a>(&'a self, net: &'a NetworkRecord) -> BoxFut<'a, Result<()>>;
    fn list_networks(&self) -> BoxFut<'_, Result<Vec<NetworkRecord>>>;
    fn get_network<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<Option<NetworkRecord>>>;

    fn upsert_asset<'a>(&'a self, asset: &'a AssetRecord) -> BoxFut<'a, Result<()>>;
    fn get_asset<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<Option<AssetRecord>>>;

    fn upsert_vault<'a>(&'a self, vault: &'a VaultRow) -> BoxFut<'a, Result<()>>;
    fn list_vaults(&self) -> BoxFut<'_, Result<Vec<VaultRow>>>;
    fn get_vault<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<Option<VaultRow>>>;

    fn upsert_wallet<'a>(&'a self, w: &'a WalletRow) -> BoxFut<'a, Result<()>>;
    fn get_wallet<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: &'a str,
    ) -> BoxFut<'a, Result<Option<WalletRow>>>;
    fn list_wallets<'a>(&'a self, vault_id: &'a str) -> BoxFut<'a, Result<Vec<WalletRow>>>;
    fn set_wallet_archived<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: &'a str,
        archived: bool,
    ) -> BoxFut<'a, Result<bool>>;

    fn upsert_address<'a>(&'a self, a: &'a WalletAddressRow) -> BoxFut<'a, Result<()>>;
    fn get_address<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: &'a str,
        address_id: &'a str,
    ) -> BoxFut<'a, Result<Option<WalletAddressRow>>>;
    fn list_addresses<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: &'a str,
    ) -> BoxFut<'a, Result<Vec<WalletAddressRow>>>;
    fn find_address_by_value<'a>(
        &'a self,
        addr: &'a str,
    ) -> BoxFut<'a, Result<Option<WalletAddressRow>>>;

    fn get_balance<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: &'a str,
        address_id: &'a str,
        asset_id: &'a str,
    ) -> BoxFut<'a, Result<Option<BalanceRow>>>;
    fn list_balances<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: Option<&'a str>,
        address_id: Option<&'a str>,
    ) -> BoxFut<'a, Result<Vec<BalanceRow>>>;

    fn insert_utxo<'a>(&'a self, u: &'a UtxoRow) -> BoxFut<'a, Result<()>>;
    fn list_utxos<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: Option<&'a str>,
    ) -> BoxFut<'a, Result<Vec<UtxoRow>>>;

    fn get_external_balance<'a>(
        &'a self,
        address: &'a str,
        asset_id: &'a str,
    ) -> BoxFut<'a, Result<Option<ExternalBalanceRow>>>;
    fn list_external_balances<'a>(
        &'a self,
        address: &'a str,
    ) -> BoxFut<'a, Result<Vec<ExternalBalanceRow>>>;

    fn update_transaction_note<'a>(
        &'a self,
        vault_id: &'a str,
        tx_id: &'a str,
        note: Option<&'a str>,
        updated_at: DateTime<Utc>,
    ) -> BoxFut<'a, Result<bool>>;
    fn get_transaction<'a>(
        &'a self,
        vault_id: &'a str,
        tx_id: &'a str,
    ) -> BoxFut<'a, Result<Option<TransactionRow>>>;
    fn list_transactions<'a>(
        &'a self,
        vault_id: &'a str,
    ) -> BoxFut<'a, Result<Vec<TransactionRow>>>;
    fn get_idempotency<'a>(
        &'a self,
        vault_id: &'a str,
        request_id: &'a str,
    ) -> BoxFut<'a, Result<Option<String>>>;
    fn record_vote<'a>(
        &'a self,
        vault_id: &'a str,
        tx_id: &'a str,
        voter: &'a str,
        vote: &'a str,
        created_at: DateTime<Utc>,
    ) -> BoxFut<'a, Result<u32>>;

    fn get_vault_config<'a>(
        &'a self,
        vault_id: &'a str,
    ) -> BoxFut<'a, Result<Option<RuntimeConfig>>>;
    fn put_vault_config<'a>(
        &'a self,
        vault_id: &'a str,
        cfg: &'a RuntimeConfig,
    ) -> BoxFut<'a, Result<()>>;

    fn upsert_webhook<'a>(&'a self, t: &'a WebhookTarget) -> BoxFut<'a, Result<()>>;
    fn delete_webhook_row<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<bool>>;
    fn list_webhook_rows(&self) -> BoxFut<'_, Result<Vec<WebhookTarget>>>;

    fn upsert_webhook_delivery<'a>(&'a self, d: &'a WebhookDelivery) -> BoxFut<'a, Result<()>>;
    fn list_webhook_delivery_rows(&self) -> BoxFut<'_, Result<Vec<WebhookDelivery>>>;

    fn upsert_fault_rule<'a>(&'a self, f: &'a FaultRule) -> BoxFut<'a, Result<()>>;
    fn delete_fault_rule_row<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<bool>>;
    fn clear_fault_rule_rows(&self) -> BoxFut<'_, Result<()>>;
    fn list_fault_rule_rows(&self) -> BoxFut<'_, Result<Vec<FaultRule>>>;
}

/// Generic SQL repository instantiated for `sqlx::Sqlite` and `sqlx::Postgres`.
pub(crate) struct SqlRepo<DB: sqlx::Database> {
    pub(super) pool: sqlx::Pool<DB>,
}

impl<DB: sqlx::Database> SqlRepo<DB> {
    pub const fn new(pool: sqlx::Pool<DB>) -> Self {
        Self { pool }
    }
}

impl<DB> Repo for SqlRepo<DB>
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
    fn begin(&self) -> BoxFut<'_, Result<DbTx<'_>>> {
        Box::pin(async move {
            let tx = self.pool.begin().await?;
            Ok(DbTx(Box::new(SqlTx { tx })))
        })
    }

    fn reset_tables(&self) -> BoxFut<'_, Result<()>> {
        Box::pin(async move {
            const TABLES: &[&str] = &[
                "transaction_votes",
                "transaction_destinations",
                "idempotency_keys",
                "transactions",
                "utxos",
                "balances",
                "external_balances",
                "wallet_addresses",
                "wallet_networks",
                "wallets",
                "vault_config_aml_blocked",
                "vault_configs",
                "vaults",
                "webhook_deliveries",
                "webhook_event_types",
                "webhooks",
                "fault_rule_event_types",
                "fault_rules",
                "assets",
                "networks",
            ];
            for table in TABLES {
                let sql = format!("DELETE FROM {table}");
                sqlx::query::<DB>(&sql).execute(&self.pool).await?;
            }
            Ok(())
        })
    }

    fn upsert_network<'a>(&'a self, net: &'a NetworkRecord) -> BoxFut<'a, Result<()>> {
        Box::pin(self.upsert_network_impl(net))
    }
    fn list_networks(&self) -> BoxFut<'_, Result<Vec<NetworkRecord>>> {
        Box::pin(self.list_networks_impl())
    }
    fn get_network<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<Option<NetworkRecord>>> {
        Box::pin(self.get_network_impl(id))
    }
    fn upsert_asset<'a>(&'a self, asset: &'a AssetRecord) -> BoxFut<'a, Result<()>> {
        Box::pin(self.upsert_asset_impl(asset))
    }
    fn get_asset<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<Option<AssetRecord>>> {
        Box::pin(self.get_asset_impl(id))
    }
    fn upsert_vault<'a>(&'a self, vault: &'a VaultRow) -> BoxFut<'a, Result<()>> {
        Box::pin(self.upsert_vault_impl(vault))
    }
    fn list_vaults(&self) -> BoxFut<'_, Result<Vec<VaultRow>>> {
        Box::pin(self.list_vaults_impl())
    }
    fn get_vault<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<Option<VaultRow>>> {
        Box::pin(self.get_vault_impl(id))
    }
    fn upsert_wallet<'a>(&'a self, w: &'a WalletRow) -> BoxFut<'a, Result<()>> {
        Box::pin(self.upsert_wallet_impl(w))
    }
    fn get_wallet<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: &'a str,
    ) -> BoxFut<'a, Result<Option<WalletRow>>> {
        Box::pin(self.get_wallet_impl(vault_id, wallet_id))
    }
    fn list_wallets<'a>(&'a self, vault_id: &'a str) -> BoxFut<'a, Result<Vec<WalletRow>>> {
        Box::pin(self.list_wallets_impl(vault_id))
    }
    fn set_wallet_archived<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: &'a str,
        archived: bool,
    ) -> BoxFut<'a, Result<bool>> {
        Box::pin(self.set_wallet_archived_impl(vault_id, wallet_id, archived))
    }
    fn upsert_address<'a>(&'a self, a: &'a WalletAddressRow) -> BoxFut<'a, Result<()>> {
        Box::pin(self.upsert_address_impl(a))
    }
    fn get_address<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: &'a str,
        address_id: &'a str,
    ) -> BoxFut<'a, Result<Option<WalletAddressRow>>> {
        Box::pin(self.get_address_impl(vault_id, wallet_id, address_id))
    }
    fn list_addresses<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: &'a str,
    ) -> BoxFut<'a, Result<Vec<WalletAddressRow>>> {
        Box::pin(self.list_addresses_impl(vault_id, wallet_id))
    }
    fn find_address_by_value<'a>(
        &'a self,
        addr: &'a str,
    ) -> BoxFut<'a, Result<Option<WalletAddressRow>>> {
        Box::pin(self.find_address_by_value_impl(addr))
    }
    fn get_balance<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: &'a str,
        address_id: &'a str,
        asset_id: &'a str,
    ) -> BoxFut<'a, Result<Option<BalanceRow>>> {
        Box::pin(self.get_balance_impl(vault_id, wallet_id, address_id, asset_id))
    }
    fn list_balances<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: Option<&'a str>,
        address_id: Option<&'a str>,
    ) -> BoxFut<'a, Result<Vec<BalanceRow>>> {
        Box::pin(self.list_balances_impl(vault_id, wallet_id, address_id))
    }
    fn insert_utxo<'a>(&'a self, u: &'a UtxoRow) -> BoxFut<'a, Result<()>> {
        Box::pin(self.insert_utxo_impl(u))
    }
    fn list_utxos<'a>(
        &'a self,
        vault_id: &'a str,
        wallet_id: Option<&'a str>,
    ) -> BoxFut<'a, Result<Vec<UtxoRow>>> {
        Box::pin(self.list_utxos_impl(vault_id, wallet_id))
    }
    fn get_external_balance<'a>(
        &'a self,
        address: &'a str,
        asset_id: &'a str,
    ) -> BoxFut<'a, Result<Option<ExternalBalanceRow>>> {
        Box::pin(self.get_external_balance_impl(address, asset_id))
    }
    fn list_external_balances<'a>(
        &'a self,
        address: &'a str,
    ) -> BoxFut<'a, Result<Vec<ExternalBalanceRow>>> {
        Box::pin(self.list_external_balances_impl(address))
    }
    fn update_transaction_note<'a>(
        &'a self,
        vault_id: &'a str,
        tx_id: &'a str,
        note: Option<&'a str>,
        updated_at: DateTime<Utc>,
    ) -> BoxFut<'a, Result<bool>> {
        Box::pin(self.update_transaction_note_impl(vault_id, tx_id, note, updated_at))
    }
    fn get_transaction<'a>(
        &'a self,
        vault_id: &'a str,
        tx_id: &'a str,
    ) -> BoxFut<'a, Result<Option<TransactionRow>>> {
        Box::pin(self.get_transaction_impl(vault_id, tx_id))
    }
    fn list_transactions<'a>(
        &'a self,
        vault_id: &'a str,
    ) -> BoxFut<'a, Result<Vec<TransactionRow>>> {
        Box::pin(self.list_transactions_impl(vault_id))
    }
    fn get_idempotency<'a>(
        &'a self,
        vault_id: &'a str,
        request_id: &'a str,
    ) -> BoxFut<'a, Result<Option<String>>> {
        Box::pin(self.get_idempotency_impl(vault_id, request_id))
    }
    fn record_vote<'a>(
        &'a self,
        vault_id: &'a str,
        tx_id: &'a str,
        voter: &'a str,
        vote: &'a str,
        created_at: DateTime<Utc>,
    ) -> BoxFut<'a, Result<u32>> {
        Box::pin(self.record_vote_impl(vault_id, tx_id, voter, vote, created_at))
    }
    fn get_vault_config<'a>(
        &'a self,
        vault_id: &'a str,
    ) -> BoxFut<'a, Result<Option<RuntimeConfig>>> {
        Box::pin(self.get_vault_config_impl(vault_id))
    }
    fn put_vault_config<'a>(
        &'a self,
        vault_id: &'a str,
        cfg: &'a RuntimeConfig,
    ) -> BoxFut<'a, Result<()>> {
        Box::pin(self.put_vault_config_impl(vault_id, cfg))
    }
    fn upsert_webhook<'a>(&'a self, t: &'a WebhookTarget) -> BoxFut<'a, Result<()>> {
        Box::pin(self.upsert_webhook_impl(t))
    }
    fn delete_webhook_row<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<bool>> {
        Box::pin(self.delete_webhook_row_impl(id))
    }
    fn list_webhook_rows(&self) -> BoxFut<'_, Result<Vec<WebhookTarget>>> {
        Box::pin(self.list_webhook_rows_impl())
    }
    fn upsert_webhook_delivery<'a>(&'a self, d: &'a WebhookDelivery) -> BoxFut<'a, Result<()>> {
        Box::pin(self.upsert_webhook_delivery_impl(d))
    }
    fn list_webhook_delivery_rows(&self) -> BoxFut<'_, Result<Vec<WebhookDelivery>>> {
        Box::pin(self.list_webhook_delivery_rows_impl())
    }
    fn upsert_fault_rule<'a>(&'a self, f: &'a FaultRule) -> BoxFut<'a, Result<()>> {
        Box::pin(self.upsert_fault_rule_impl(f))
    }
    fn delete_fault_rule_row<'a>(&'a self, id: &'a str) -> BoxFut<'a, Result<bool>> {
        Box::pin(self.delete_fault_rule_row_impl(id))
    }
    fn clear_fault_rule_rows(&self) -> BoxFut<'_, Result<()>> {
        Box::pin(self.clear_fault_rule_rows_impl())
    }
    fn list_fault_rule_rows(&self) -> BoxFut<'_, Result<Vec<FaultRule>>> {
        Box::pin(self.list_fault_rule_rows_impl())
    }
}

// ---- Public Store facade delegating to the active backend ----

impl Store {
    pub async fn upsert_network(&self, net: &NetworkRecord) -> Result<()> {
        self.repo().upsert_network(net).await
    }
    pub async fn list_networks(&self) -> Result<Vec<NetworkRecord>> {
        self.repo().list_networks().await
    }
    pub async fn get_network(&self, id: &str) -> Result<Option<NetworkRecord>> {
        self.repo().get_network(id).await
    }
    pub async fn upsert_asset(&self, asset: &AssetRecord) -> Result<()> {
        self.repo().upsert_asset(asset).await
    }
    pub async fn get_asset(&self, id: &str) -> Result<Option<AssetRecord>> {
        self.repo().get_asset(id).await
    }
    pub async fn upsert_vault(&self, vault: &VaultRow) -> Result<()> {
        self.repo().upsert_vault(vault).await
    }
    pub async fn list_vaults(&self) -> Result<Vec<VaultRow>> {
        self.repo().list_vaults().await
    }
    pub async fn get_vault(&self, id: &str) -> Result<Option<VaultRow>> {
        self.repo().get_vault(id).await
    }
    pub async fn upsert_wallet(&self, w: &WalletRow) -> Result<()> {
        self.repo().upsert_wallet(w).await
    }
    pub async fn get_wallet(&self, vault_id: &str, wallet_id: &str) -> Result<Option<WalletRow>> {
        self.repo().get_wallet(vault_id, wallet_id).await
    }
    pub async fn list_wallets(&self, vault_id: &str) -> Result<Vec<WalletRow>> {
        self.repo().list_wallets(vault_id).await
    }
    pub async fn set_wallet_archived(
        &self,
        vault_id: &str,
        wallet_id: &str,
        archived: bool,
    ) -> Result<bool> {
        self.repo()
            .set_wallet_archived(vault_id, wallet_id, archived)
            .await
    }
    pub async fn upsert_address(&self, a: &WalletAddressRow) -> Result<()> {
        self.repo().upsert_address(a).await
    }
    pub async fn get_address(
        &self,
        vault_id: &str,
        wallet_id: &str,
        address_id: &str,
    ) -> Result<Option<WalletAddressRow>> {
        self.repo()
            .get_address(vault_id, wallet_id, address_id)
            .await
    }
    pub async fn list_addresses(
        &self,
        vault_id: &str,
        wallet_id: &str,
    ) -> Result<Vec<WalletAddressRow>> {
        self.repo().list_addresses(vault_id, wallet_id).await
    }
    pub async fn find_address_by_value(&self, addr: &str) -> Result<Option<WalletAddressRow>> {
        self.repo().find_address_by_value(addr).await
    }
    pub async fn get_balance(
        &self,
        vault_id: &str,
        wallet_id: &str,
        address_id: &str,
        asset_id: &str,
    ) -> Result<Option<BalanceRow>> {
        self.repo()
            .get_balance(vault_id, wallet_id, address_id, asset_id)
            .await
    }
    pub async fn get_balance_tx(
        &self,
        tx: &mut DbTx<'_>,
        vault_id: &str,
        wallet_id: &str,
        address_id: &str,
        asset_id: &str,
    ) -> Result<Option<BalanceRow>> {
        tx.0.get_balance(vault_id, wallet_id, address_id, asset_id)
            .await
    }
    pub async fn cas_balance_tx(
        &self,
        tx: &mut DbTx<'_>,
        b: &BalanceRow,
        expected_version: Option<i64>,
    ) -> Result<bool> {
        tx.0.cas_balance(b, expected_version).await
    }
    pub async fn list_balances(
        &self,
        vault_id: &str,
        wallet_id: Option<&str>,
        address_id: Option<&str>,
    ) -> Result<Vec<BalanceRow>> {
        self.repo()
            .list_balances(vault_id, wallet_id, address_id)
            .await
    }
    pub async fn insert_utxo(&self, u: &UtxoRow) -> Result<()> {
        self.repo().insert_utxo(u).await
    }
    pub async fn list_utxos(
        &self,
        vault_id: &str,
        wallet_id: Option<&str>,
    ) -> Result<Vec<UtxoRow>> {
        self.repo().list_utxos(vault_id, wallet_id).await
    }
    pub async fn get_external_balance(
        &self,
        address: &str,
        asset_id: &str,
    ) -> Result<Option<ExternalBalanceRow>> {
        self.repo().get_external_balance(address, asset_id).await
    }
    pub async fn get_external_balance_tx(
        &self,
        tx: &mut DbTx<'_>,
        address: &str,
        asset_id: &str,
    ) -> Result<Option<ExternalBalanceRow>> {
        tx.0.get_external_balance(address, asset_id).await
    }
    pub async fn cas_external_balance_tx(
        &self,
        tx: &mut DbTx<'_>,
        b: &ExternalBalanceRow,
        expected_version: Option<i64>,
    ) -> Result<bool> {
        tx.0.cas_external_balance(b, expected_version).await
    }
    pub async fn list_external_balances(&self, address: &str) -> Result<Vec<ExternalBalanceRow>> {
        self.repo().list_external_balances(address).await
    }
    pub async fn update_transaction_note(
        &self,
        vault_id: &str,
        tx_id: &str,
        note: Option<&str>,
        updated_at: DateTime<Utc>,
    ) -> Result<bool> {
        self.repo()
            .update_transaction_note(vault_id, tx_id, note, updated_at)
            .await
    }
    pub async fn insert_transaction_tx(
        &self,
        db_tx: &mut DbTx<'_>,
        tx: &TransactionRow,
    ) -> Result<()> {
        db_tx.0.insert_transaction(tx).await
    }
    pub async fn cas_transaction_tx(
        &self,
        db_tx: &mut DbTx<'_>,
        tx: &TransactionRow,
        expected_version: i64,
    ) -> Result<bool> {
        db_tx.0.cas_transaction(tx, expected_version).await
    }
    pub async fn get_transaction(
        &self,
        vault_id: &str,
        tx_id: &str,
    ) -> Result<Option<TransactionRow>> {
        self.repo().get_transaction(vault_id, tx_id).await
    }
    pub async fn get_transaction_tx(
        &self,
        db_tx: &mut DbTx<'_>,
        vault_id: &str,
        tx_id: &str,
    ) -> Result<Option<TransactionRow>> {
        db_tx.0.get_transaction(vault_id, tx_id).await
    }
    pub async fn list_transactions(&self, vault_id: &str) -> Result<Vec<TransactionRow>> {
        self.repo().list_transactions(vault_id).await
    }
    pub async fn get_idempotency(
        &self,
        vault_id: &str,
        request_id: &str,
    ) -> Result<Option<String>> {
        self.repo().get_idempotency(vault_id, request_id).await
    }
    pub async fn claim_idempotency_tx(
        &self,
        db_tx: &mut DbTx<'_>,
        vault_id: &str,
        request_id: &str,
        tx_id: &str,
        created_at: DateTime<Utc>,
    ) -> Result<bool> {
        db_tx
            .0
            .claim_idempotency(vault_id, request_id, tx_id, created_at)
            .await
    }
    pub async fn find_address_by_value_tx(
        &self,
        db_tx: &mut DbTx<'_>,
        address: &str,
    ) -> Result<Option<WalletAddressRow>> {
        db_tx.0.find_address_by_value(address).await
    }
    pub async fn record_vote(
        &self,
        vault_id: &str,
        tx_id: &str,
        voter: &str,
        vote: &str,
        created_at: DateTime<Utc>,
    ) -> Result<u32> {
        self.repo()
            .record_vote(vault_id, tx_id, voter, vote, created_at)
            .await
    }
    pub async fn get_vault_config(&self, vault_id: &str) -> Result<Option<RuntimeConfig>> {
        self.repo().get_vault_config(vault_id).await
    }
    pub async fn put_vault_config(&self, vault_id: &str, cfg: &RuntimeConfig) -> Result<()> {
        self.repo().put_vault_config(vault_id, cfg).await
    }
    pub async fn upsert_webhook(&self, t: &WebhookTarget) -> Result<()> {
        self.repo().upsert_webhook(t).await
    }
    pub async fn delete_webhook_row(&self, id: &str) -> Result<bool> {
        self.repo().delete_webhook_row(id).await
    }
    pub async fn list_webhook_rows(&self) -> Result<Vec<WebhookTarget>> {
        self.repo().list_webhook_rows().await
    }
    pub async fn upsert_webhook_delivery(&self, d: &WebhookDelivery) -> Result<()> {
        self.repo().upsert_webhook_delivery(d).await
    }
    pub async fn list_webhook_delivery_rows(&self) -> Result<Vec<WebhookDelivery>> {
        self.repo().list_webhook_delivery_rows().await
    }
    pub async fn upsert_fault_rule(&self, f: &FaultRule) -> Result<()> {
        self.repo().upsert_fault_rule(f).await
    }
    pub async fn delete_fault_rule_row(&self, id: &str) -> Result<bool> {
        self.repo().delete_fault_rule_row(id).await
    }
    pub async fn clear_fault_rule_rows(&self) -> Result<()> {
        self.repo().clear_fault_rule_rows().await
    }
    pub async fn list_fault_rule_rows(&self) -> Result<Vec<FaultRule>> {
        self.repo().list_fault_rule_rows().await
    }
}
