//! Utila v2 HTTP API handlers and router (wiring only).

pub mod balances;
mod routes;
pub mod transactions;
pub mod vaults;
pub mod wallets;

pub use routes::router;
