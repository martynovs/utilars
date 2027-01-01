//! Utila v2 HTTP API route wiring and `501 Not Implemented` fallback.

use axum::http::Uri;
use axum::routing::{get, post};
use axum::Router;

use crate::api::v2::{balances, transactions, vaults, wallets};

use crate::api::ApiErr;
use crate::engine::Engine;

/// Router mounted under `/v2`.
#[rustfmt::skip]
pub fn router() -> Router<Engine> {
    Router::new()
        .route("/vaults", get(vaults::list_vaults))
        .route("/vaults/{vault_id}", get(vaults::get_vault).post(balances::vault_post_action))
        .nest("/vaults/{vault_id}", vault_routes())
        .route("/assets:batchGet", get(vaults::batch_get_assets))
        .route("/assets/{asset_id}", get(vaults::get_asset))
        .route("/networks", get(vaults::list_networks))
        .route("/networks/{network_id}", get(vaults::get_network))
        .route("/networks/{network_id}/batchContracts/latest", get(vaults::get_latest_batch_contract))
        .fallback(unimplemented_v2)
}

#[rustfmt::skip]
fn vault_routes() -> Router<Engine> {
    Router::new()
        .route("/assets/{asset_id}", get(vaults::get_vault_asset))
        .route("/networks", get(vaults::list_vault_networks))
        .route("/wallets", get(wallets::list_wallets).post(wallets::create_wallet))
        .route("/wallets:batchGet", get(wallets::batch_get_wallets))
        .route("/wallets:batchArchive", post(wallets::batch_archive_wallets))
        .route("/wallets:batchUnarchive", post(wallets::batch_unarchive_wallets))
        .route("/wallets/{wallet_id}", get(wallets::get_wallet).post(wallets::wallet_post_action))
        .nest("/wallets/{wallet_id}", wallet_routes())
        .route("/transactions", get(transactions::list_transactions))
        .route("/transactions:initiate", post(transactions::initiate_transaction))
        .route("/transactions:batchGet", get(transactions::batch_get_transactions))
        .route("/transactions:estimateFee", post(transactions::estimate_fee))
        .route("/transactions:simulate", post(transactions::simulate_transaction))
        .route("/transactions/{tx_id}", get(transactions::get_transaction).post(transactions::tx_post_action))
        .nest("/transactions/{tx_id}", transaction_routes())
        .route("/transactionRequests/{req_id}", post(transactions::tx_request_post_action))
}

#[rustfmt::skip]
fn wallet_routes() -> Router<Engine> {
    Router::new()
        .route("/addresses", get(wallets::list_addresses).post(wallets::create_address))
        .route("/addresses:batchGet", get(wallets::batch_get_addresses))
        .route("/addresses/{address_id}", get(wallets::get_address).post(balances::address_post_action))
}

#[rustfmt::skip]
fn transaction_routes() -> Router<Engine> {
    Router::new()
        .route("/amlScreening", get(transactions::get_aml_screening))
        .route("/simulations/latest", get(transactions::get_latest_simulation))
}

async fn unimplemented_v2(uri: Uri) -> ApiErr {
    ApiErr::unimplemented(&format!("/v2{}", uri.path()))
}
