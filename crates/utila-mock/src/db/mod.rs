//! Persistent multi-backend SQL storage layer (wiring only).

pub mod address;
pub mod catalog;
pub mod repo;
mod store;

pub(crate) use store::BoxFut;
#[doc(hidden)]
pub use store::{normalize_sqlite_url, DbDialect};
pub use store::{
    BalanceRow, DbTx, ExternalBalanceRow, Store, TransactionRow, UtxoRow, VaultRow,
    WalletAddressRow, WalletRow,
};
