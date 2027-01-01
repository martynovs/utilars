//! Multi-backend SQL storage layer (`sqlite::memory:`, file SQLite, and Postgres) via `sqlx`.

use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr as _;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use sqlx::postgres::PgPoolOptions;
use sqlx::sqlite::SqlitePoolOptions;
use utilars::{AddressId, AssetId, TransactionId, VaultId, WalletId};

use crate::config::DbBackend;
use crate::db::catalog::{default_assets, default_networks};
use crate::db::repo::{Repo, RepoTx, SqlRepo};

const SQLITE_SCHEMA: &str = include_str!("../../migrations/sqlite/0001_init.sql");
const POSTGRES_SCHEMA: &str = include_str!("../../migrations/postgres/0001_init.sql");

pub(crate) type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Database dialect abstraction unifying `sqlx::Sqlite` and `sqlx::Postgres` with native
/// SQL types (`TIMESTAMP`/`TIMESTAMPTZ`, `BOOLEAN`, `INTEGER`, `BIGINT`, and `NUMERIC` on Postgres).
#[doc(hidden)]
pub trait DbDialect: sqlx::Database
where
    for<'q> Self::Arguments<'q>: sqlx::IntoArguments<'q, Self>,
    for<'c> &'c mut Self::Connection: sqlx::Executor<'c, Database = Self>,
    for<'c> &'c sqlx::Pool<Self>: sqlx::Executor<'c, Database = Self>,
    for<'a> String: sqlx::Encode<'a, Self> + sqlx::Decode<'a, Self> + sqlx::Type<Self>,
    for<'a> &'a str: sqlx::Encode<'a, Self> + sqlx::Type<Self>,
    for<'a> Option<String>: sqlx::Encode<'a, Self> + sqlx::Decode<'a, Self> + sqlx::Type<Self>,
    for<'a> Option<&'a str>: sqlx::Encode<'a, Self> + sqlx::Type<Self>,
    for<'a> bool: sqlx::Encode<'a, Self> + sqlx::Decode<'a, Self> + sqlx::Type<Self>,
    for<'a> i32: sqlx::Encode<'a, Self> + sqlx::Decode<'a, Self> + sqlx::Type<Self>,
    for<'a> Option<i32>: sqlx::Encode<'a, Self> + sqlx::Decode<'a, Self> + sqlx::Type<Self>,
    for<'a> i64: sqlx::Encode<'a, Self> + sqlx::Decode<'a, Self> + sqlx::Type<Self>,
    for<'a> Option<i64>: sqlx::Encode<'a, Self> + sqlx::Decode<'a, Self> + sqlx::Type<Self>,
    for<'a> DateTime<Utc>: sqlx::Encode<'a, Self> + sqlx::Decode<'a, Self> + sqlx::Type<Self>,
    for<'a> Option<DateTime<Utc>>:
        sqlx::Encode<'a, Self> + sqlx::Decode<'a, Self> + sqlx::Type<Self>,
    for<'a> sqlx::types::Json<serde_json::Value>:
        sqlx::Encode<'a, Self> + sqlx::Decode<'a, Self> + sqlx::Type<Self>,
    for<'a> Self::Amount: sqlx::Encode<'a, Self> + sqlx::Decode<'a, Self> + sqlx::Type<Self>,
    for<'a> Option<Self::Amount>:
        sqlx::Encode<'a, Self> + sqlx::Decode<'a, Self> + sqlx::Type<Self>,
    usize: sqlx::ColumnIndex<Self::Row>,
    for<'a> &'a str: sqlx::ColumnIndex<Self::Row>,
{
    type Amount: Send + Sync + Unpin;

    const JSONB_INSERT_EXPR: &'static str;
    const JSONB_SELECT_COL: &'static str;

    fn sql(sqlite_sql: &str) -> Cow<'_, str>;
    fn rows_affected(res: &Self::QueryResult) -> u64;
    fn encode_amount(s: &str) -> Self::Amount;
    fn decode_amount(a: Self::Amount) -> String;
}

impl DbDialect for sqlx::Sqlite {
    type Amount = String;

    const JSONB_INSERT_EXPR: &'static str = "jsonb(?)";
    const JSONB_SELECT_COL: &'static str = "json(payload) AS payload";

    fn sql(sqlite_sql: &str) -> Cow<'_, str> {
        Cow::Borrowed(sqlite_sql)
    }

    fn rows_affected(res: &Self::QueryResult) -> u64 {
        res.rows_affected()
    }

    fn encode_amount(s: &str) -> Self::Amount {
        s.to_string()
    }

    fn decode_amount(a: Self::Amount) -> String {
        a
    }
}

impl DbDialect for sqlx::Postgres {
    type Amount = Decimal;

    const JSONB_INSERT_EXPR: &'static str = "?";
    const JSONB_SELECT_COL: &'static str = "payload";

    fn sql(sqlite_sql: &str) -> Cow<'_, str> {
        Cow::Owned(rewrite_sql_for_postgres(sqlite_sql))
    }

    fn rows_affected(res: &Self::QueryResult) -> u64 {
        res.rows_affected()
    }

    fn encode_amount(s: &str) -> Self::Amount {
        Decimal::from_str(s.trim()).unwrap_or(Decimal::ZERO)
    }

    fn decode_amount(a: Self::Amount) -> String {
        a.normalize().to_string()
    }
}

/// Persistent store backed by a typed SQLite or Postgres pool.
#[derive(Clone)]
pub struct Store {
    repo: Arc<dyn Repo>,
    backend: DbBackend,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("backend", &self.backend)
            .finish_non_exhaustive()
    }
}

/// Active ACID SQL transaction over the underlying SQLite or Postgres connection.
pub struct DbTx<'a>(pub(crate) Box<dyn RepoTx + Send + 'a>);

impl DbTx<'_> {
    /// Commit the SQL transaction.
    pub async fn commit(self) -> Result<()> {
        self.0.commit().await
    }

    /// Roll back the SQL transaction and return the connection to the pool immediately.
    pub async fn rollback(self) -> Result<()> {
        self.0.rollback().await
    }
}

/// Stored vault row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultRow {
    pub id: VaultId,
    pub display_name: String,
    pub created_at: DateTime<Utc>,
}

/// Stored wallet row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletRow {
    pub vault_id: VaultId,
    pub id: WalletId,
    pub display_name: String,
    pub external: bool,
    pub archived: bool,
    pub networks: Vec<String>,
    pub created_at: DateTime<Utc>,
}

/// Stored wallet address row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletAddressRow {
    pub vault_id: VaultId,
    pub wallet_id: WalletId,
    pub id: AddressId,
    pub network: String,
    pub address: String,
    pub display_name: String,
    pub created_at: DateTime<Utc>,
}

/// Stored balance row (`address_id == ""` for wallet-level balances).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceRow {
    pub vault_id: VaultId,
    pub wallet_id: WalletId,
    pub address_id: AddressId,
    pub asset_id: AssetId,
    pub amount: String,
    pub reserved: String,
    pub frozen: String,
    pub version: i64,
}

/// Stored UTXO row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UtxoRow {
    pub id: String,
    pub vault_id: VaultId,
    pub wallet_id: WalletId,
    pub address_id: AddressId,
    pub network: String,
    pub tx_hash: String,
    pub vout: u32,
    pub value: String,
    pub state: String,
    pub script_type: Option<String>,
    pub confirmations: u32,
    pub created_at: DateTime<Utc>,
}

/// Stored external balance row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalBalanceRow {
    pub address: String,
    pub asset_id: AssetId,
    pub amount: String,
    pub frozen: String,
    pub version: i64,
}

/// Stored transaction row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransactionRow {
    pub vault_id: VaultId,
    pub id: TransactionId,
    pub request_id: Option<String>,
    pub external_id: Option<String>,
    pub direction: String,
    pub state: String,
    pub sub_type: String,
    pub network: Option<String>,
    pub asset_id: Option<AssetId>,
    pub source_wallet_id: Option<WalletId>,
    pub source_address_id: AddressId,
    pub from_wallet: Option<String>,
    pub to_wallet: Option<String>,
    pub from_address: Option<String>,
    pub to_address: Option<String>,
    pub sponsor: Option<String>,
    pub tx_hash: Option<String>,
    pub block_number: Option<String>,
    pub spam: bool,
    pub note: Option<String>,
    pub error_message: Option<String>,
    pub pending_approver: Option<String>,
    pub reserved: bool,
    pub settled: bool,
    pub destinations: Vec<(String, String)>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub version: i64,
}

async fn init_repo<DB>(pool: sqlx::Pool<DB>, schema: &str) -> Result<Arc<dyn Repo>>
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
    for stmt in schema.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        sqlx::query::<DB>(stmt).execute(&pool).await?;
    }
    Ok(Arc::new(SqlRepo::new(pool)))
}

impl Store {
    /// Connect to `database_url`, apply embedded schema migrations, and seed the default catalog.
    pub async fn connect(database_url: &str) -> Result<Self> {
        let backend = DbBackend::from_url(database_url);
        let repo: Arc<dyn Repo> = match backend {
            DbBackend::Postgres => {
                let pool = PgPoolOptions::new()
                    .max_connections(8)
                    .connect(database_url)
                    .await
                    .with_context(|| format!("connect database {database_url}"))?;
                init_repo(pool, POSTGRES_SCHEMA).await?
            }
            DbBackend::Memory | DbBackend::Sqlite => {
                let connect_url = normalize_sqlite_url(database_url, backend);
                let max_conns = if backend == DbBackend::Memory { 1 } else { 8 };
                let mut opts = SqlitePoolOptions::new().max_connections(max_conns);
                if backend == DbBackend::Memory {
                    opts = opts.idle_timeout(None).max_lifetime(None);
                }
                if backend == DbBackend::Sqlite {
                    opts = opts.after_connect(|conn, _meta| {
                        Box::pin(async move {
                            drop(
                                sqlx::query("PRAGMA busy_timeout = 5000")
                                    .execute(conn)
                                    .await,
                            );
                            Ok(())
                        })
                    });
                }
                let pool = opts
                    .connect(&connect_url)
                    .await
                    .with_context(|| format!("connect database {database_url}"))?;
                if backend == DbBackend::Sqlite {
                    drop(
                        sqlx::query("PRAGMA journal_mode = WAL")
                            .execute(&pool)
                            .await,
                    );
                }
                init_repo(pool, SQLITE_SCHEMA).await?
            }
        };

        let store = Self { repo, backend };
        store.seed_default_catalog().await?;
        Ok(store)
    }

    pub const fn backend(&self) -> DbBackend {
        self.backend
    }

    pub(crate) fn repo(&self) -> &dyn Repo {
        self.repo.as_ref()
    }

    /// Start an ACID SQL transaction for atomic OCC read-modify-write operations.
    pub async fn begin(&self) -> Result<DbTx<'_>> {
        self.repo.begin().await
    }

    /// Seed the built-in networks and assets idempotently.
    pub async fn seed_default_catalog(&self) -> Result<()> {
        for net in default_networks() {
            self.upsert_network(&net).await?;
        }
        for asset in default_assets() {
            self.upsert_asset(&asset).await?;
        }
        Ok(())
    }

    /// Wipe all tables; when `reseed_catalog` is true, restores the default networks & assets.
    pub async fn reset(&self, reseed_catalog: bool) -> Result<()> {
        self.repo.reset_tables().await?;
        if reseed_catalog {
            self.seed_default_catalog().await?;
        }
        Ok(())
    }
}

fn rewrite_sql_for_postgres(sqlite_sql: &str) -> String {
    let mut out = String::with_capacity(sqlite_sql.len() + 16);
    let mut idx = 1_usize;
    for ch in sqlite_sql.chars() {
        if ch == '?' {
            out.push('$');
            out.push_str(&idx.to_string());
            idx += 1;
        } else {
            out.push(ch);
        }
    }
    out
}

#[doc(hidden)]
pub fn normalize_sqlite_url(url: &str, backend: DbBackend) -> String {
    if backend != DbBackend::Sqlite || url.contains("mode=") {
        return url.to_string();
    }
    if url.contains('?') {
        format!("{url}&mode=rwc")
    } else {
        format!("{url}?mode=rwc")
    }
}
