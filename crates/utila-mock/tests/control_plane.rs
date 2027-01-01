//! Broad endpoint, webhook-delivery, replay, fault, and edge-case integration tests for `utila-mock`.

#![forbid(clippy::too_many_lines)]

use std::sync::Arc;

use axum::http::StatusCode;
use axum::routing::post;
use axum::Router;
use chrono::Utc;
use rust_decimal::dec;
use serde_json::{json, Value};
use utila_mock::api::control::{SeedRequest, SeedVault, SeedWallet};
use utila_mock::auth::AuthConfig;
use utila_mock::config::{
    AssetAmount, Clock, ConfigPatch, FakeClock, PatchField, RuntimeConfig, TxMode,
    DEFAULT_JWT_AUDIENCE,
};
use utila_mock::engine::transactions::ExternalTransferRequest;
use utila_mock::faults::{CreateFaultRequest, FaultAction, FaultMatch};
use utila_mock::TestServer;
use utilars::wire::V2TransactionStateEnum;
use utilars::{
    AssetId, BatchAssetTransfer, BatchDestination, EvmAccountDelegation, EvmPersonalSign,
    EvmTransaction, EvmTypedData, NetworkId, Priority, ReplacementType, VaultId, Vote, WalletId,
};

fn seed_with_btc_and_eth() -> SeedRequest {
    SeedRequest {
        vaults: vec![SeedVault {
            id: Some("v1".into()),
            display_name: "Coverage Vault".into(),
            wallets: vec![SeedWallet {
                id: Some("w1".into()),
                display_name: "Main Wallet".into(),
                external: false,
                archived: false,
                networks: vec![
                    "networks/ethereum-mainnet".into(),
                    "networks/bitcoin-mainnet".into(),
                ],
                addresses: vec![],
                balances: vec![AssetAmount {
                    asset: AssetId::ETH,
                    amount: "50".into(),
                    frozen: None,
                }],
            }],
            config: None,
        }],
        ..SeedRequest::default()
    }
}

async fn verify_control_plane_config_and_seeding(base: &str, http: &utilars::reqwest::Client) {
    let _gcfg: Value = http
        .get(format!("{base}/_test/config"))
        .send()
        .await
        .expect("get cfg")
        .json()
        .await
        .expect("json");
    let patch_body = ConfigPatch {
        vault_id: Some("v1".into()),
        tx_mode: Some(TxMode::Manual),
        auto_decline_above: PatchField::Clear,
        ..ConfigPatch::default()
    };
    let _pcfg: Value = http
        .patch(format!("{base}/_test/config"))
        .json(&patch_body)
        .send()
        .await
        .expect("patch cfg")
        .json()
        .await
        .expect("json");
    let _vcfg: Value = http
        .get(format!("{base}/_test/config?vaultId=v1"))
        .send()
        .await
        .expect("get vcfg")
        .json()
        .await
        .expect("json");

    assert_eq!(
        http.put(format!("{base}/_test/balances"))
            .json(&json!({
                "mode": "credit",
                "vaultId": "v1",
                "walletId": "w1",
                "asset": "assets/native.ethereum-mainnet",
                "amount": "5"
            }))
            .send()
            .await
            .expect("mutate bal")
            .status()
            .as_u16(),
        200
    );
    assert_eq!(
        http.post(format!("{base}/_test/utxos"))
            .json(&json!({
                "vaultId": "v1",
                "walletId": "w1",
                "addressId": "addr-1",
                "network": "networks/bitcoin-mainnet",
                "txHash": "0xbtc1",
                "vout": 0,
                "value": "0.5",
                "scriptType": "BITCOIN_P2WPKH"
            }))
            .send()
            .await
            .expect("seed utxo")
            .status()
            .as_u16(),
        201
    );
    assert_eq!(
        http.post(format!("{base}/_test/assets"))
            .json(&json!({
                "id": "custom.token",
                "displayName": "Custom Token",
                "symbol": "CST",
                "network": "networks/ethereum-mainnet",
                "decimals": 6
            }))
            .send()
            .await
            .expect("create asset")
            .status()
            .as_u16(),
        201
    );
    assert_eq!(
        http.post(format!("{base}/_test/networks"))
            .json(&json!({
                "id": "polygon-mainnet",
                "displayName": "Polygon",
                "family": "EVM",
                "testnet": false
            }))
            .send()
            .await
            .expect("create net")
            .status()
            .as_u16(),
        201
    );
}

async fn verify_control_plane_faults_and_ext_transfer(base: &str, http: &utilars::reqwest::Client) {
    let f_created: Value = http
        .post(format!("{base}/_test/faults"))
        .json(&CreateFaultRequest {
            match_rule: FaultMatch {
                path_pattern: Some("/v2/vaults".into()),
                ..FaultMatch::default()
            },
            action: FaultAction::AuthReject {
                message: Some("forced 401".into()),
            },
            remaining: Some(1),
        })
        .send()
        .await
        .expect("create fault")
        .json()
        .await
        .expect("json");
    let fid = f_created.get("id").and_then(Value::as_str).expect("fid");
    assert_eq!(
        http.get(format!("{base}/v2/vaults"))
            .header("authorization", "Bearer any")
            .send()
            .await
            .expect("401")
            .status()
            .as_u16(),
        401
    );
    let _flist: Value = http
        .get(format!("{base}/_test/faults"))
        .send()
        .await
        .expect("list faults")
        .json()
        .await
        .expect("json");
    assert_eq!(
        http.delete(format!("{base}/_test/faults/{fid}"))
            .send()
            .await
            .expect("del fault")
            .status()
            .as_u16(),
        204
    );
    assert_eq!(
        http.delete(format!("{base}/_test/faults/{fid}"))
            .send()
            .await
            .expect("del fault 404")
            .status()
            .as_u16(),
        404
    );
    assert_eq!(
        http.delete(format!("{base}/_test/faults"))
            .send()
            .await
            .expect("clear faults")
            .status()
            .as_u16(),
        204
    );

    let ext_tr = http
        .post(format!("{base}/_test/external/transfer"))
        .json(&ExternalTransferRequest {
            from_address: "0xext_a".into(),
            to_address: "0xext_b".into(),
            asset: AssetId::ETH,
            amount: "7".into(),
            tx_hash: None,
            memo: None,
            target_state: None,
        })
        .send()
        .await
        .expect("ext transfer");
    assert_eq!(ext_tr.status().as_u16(), 201);
}

async fn verify_live_webhook_delivery_and_replay(
    server: &TestServer,
    base: &str,
    http: &utilars::reqwest::Client,
    wh_ok_id: &str,
    wh_fail_id: &str,
) {
    let client = server.client();
    let v1 = VaultId::new("v1");
    let initiated = client
        .transactions()
        .batch_asset_transfer(
            v1,
            BatchAssetTransfer {
                asset: AssetId::new("native.ethereum-mainnet"),
                source: "vaults/v1/wallets/w1".into(),
                destinations: vec![BatchDestination {
                    amount: dec!(1.5),
                    destination: "0xbatch_dest".into(),
                    note: Some("leg1".into()),
                }],
            },
        )
        .priority(Priority::High)
        .send()
        .await
        .expect("batch transfer");
    let tx_id = initiated
        .transaction
        .as_ref()
        .expect("tx")
        .name
        .as_ref()
        .expect("ref")
        .transaction
        .clone();

    let tr = http
        .post(format!(
            "{base}/_test/transactions/v1/{}/transition",
            tx_id.as_str()
        ))
        .json(&json!({ "state": "MINED" }))
        .send()
        .await
        .expect("transition");
    assert_eq!(tr.status().as_u16(), 200);
    server
        .transition_transaction(
            "v1",
            tx_id.as_str(),
            V2TransactionStateEnum::Confirmed,
            None,
            None,
            None,
        )
        .await
        .expect("direct transition");

    let deliveries: Value = http
        .get(format!("{base}/_test/webhooks/deliveries?vaultId=v1"))
        .send()
        .await
        .expect("list deliveries")
        .json()
        .await
        .expect("json");
    let first_id = deliveries
        .get("deliveries")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|d| d.get("id"))
        .and_then(Value::as_str)
        .expect("delivery id");
    let replayed = http
        .post(format!(
            "{base}/_test/webhooks/deliveries/{first_id}/replay"
        ))
        .send()
        .await
        .expect("replay");
    assert_eq!(replayed.status().as_u16(), 200);

    for (id, expected) in [(wh_ok_id, 204), (wh_fail_id, 204), (wh_ok_id, 404)] {
        assert_eq!(
            http.delete(format!("{base}/_test/webhooks/{id}"))
                .send()
                .await
                .expect("del")
                .status()
                .as_u16(),
            expected
        );
    }
}

#[tokio::test]
async fn control_plane_full_surface_and_live_webhook_delivery_replay() {
    let fake_clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Utc::now()));
    let server = TestServer::builder()
        .db_url("sqlite::memory:")
        .config(RuntimeConfig::default())
        .webhook_key_pem(include_str!("../../utilars/tests/test_key.pem"))
        .auth(AuthConfig {
            strict: false,
            public_key_pem: None,
            jwt_audience: DEFAULT_JWT_AUDIENCE.into(),
            jwt_subject: None,
        })
        .clock(fake_clock)
        .start()
        .await
        .expect("start");
    let _ = server.engine();
    assert_eq!(
        server
            .patch_config(&ConfigPatch::default())
            .await
            .expect("config")
            .tx_mode,
        TxMode::Auto
    );
    let base = server.base_url();
    let http = utilars::reqwest::Client::new();

    // Seed via TestServer::seed
    let _ = server.seed(&seed_with_btc_and_eth()).await.expect("seed");

    // Start a real local webhook receiver
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind receiver");
    let recv_addr = listener.local_addr().expect("addr");
    let recv_router = Router::new()
        .route("/ok", post(|| async { StatusCode::OK }))
        .route(
            "/fail",
            post(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
        );
    let recv_task = tokio::spawn(async move {
        drop(axum::serve(listener, recv_router).await);
    });

    // Register, list, and delete webhooks
    let wh_ok: Value = http
        .post(format!("{base}/_test/webhooks"))
        .json(&json!({ "url": format!("http://{recv_addr}/ok"), "vaultId": "v1" }))
        .send()
        .await
        .expect("create wh")
        .json()
        .await
        .expect("json");
    let wh_ok_id = wh_ok.get("id").and_then(Value::as_str).expect("id");

    let wh_fail: Value = http
        .post(format!("{base}/_test/webhooks"))
        .json(&json!({ "url": format!("http://{recv_addr}/fail") }))
        .send()
        .await
        .expect("create fail wh")
        .json()
        .await
        .expect("json");
    let wh_fail_id = wh_fail.get("id").and_then(Value::as_str).expect("id");

    let wh_list: Value = http
        .get(format!("{base}/_test/webhooks"))
        .send()
        .await
        .expect("list wh")
        .json()
        .await
        .expect("json");
    assert_eq!(
        wh_list
            .get("webhooks")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(2)
    );

    verify_control_plane_config_and_seeding(base, &http).await;
    verify_live_webhook_delivery_and_replay(&server, base, &http, wh_ok_id, wh_fail_id).await;
    verify_control_plane_faults_and_ext_transfer(base, &http).await;

    server.reset(true).await.expect("reset");
    recv_task.abort();
}

async fn verify_v2_wallets_and_balances_surface(
    client: &utilars::UtilaClient,
    base: &str,
    http: &utilars::reqwest::Client,
    v1: &VaultId,
    w1: &WalletId,
) {
    let va = client
        .assets()
        .get_for_vault(v1.clone(), AssetId::new("native.ethereum-mainnet"))
        .await
        .expect("vault asset");
    assert_eq!(va.symbol, "ETH");
    let vn = client
        .networks()
        .list_for_vault(v1.clone())
        .send()
        .await
        .expect("vault nets");
    assert!(!vn.networks.is_empty());

    let gw = client
        .wallets()
        .get(v1.clone(), w1.clone())
        .await
        .expect("get wallet");
    assert_eq!(gw.display_name.as_deref(), Some("Main Wallet"));
    let _wl = http
        .get(format!(
            "{base}/v2/vaults/v1/wallets?filter=displayName%3D%22Main%20Wallet%22&orderBy=displayName%20desc"
        ))
        .header("authorization", "Bearer any")
        .send()
        .await
        .expect("filtered wallets");
    let _al = http
        .get(format!(
            "{base}/v2/vaults/v1/wallets/w1/addresses?filter=network(%22networks/ethereum-mainnet%22)"
        ))
        .header("authorization", "Bearer any")
        .send()
        .await
        .expect("filtered addrs");
    let wbatch = client
        .wallets()
        .batch_get(v1.clone(), std::slice::from_ref(w1))
        .await
        .expect("batch_get wallets");
    assert_eq!(wbatch.len(), 1);
    client
        .wallets()
        .batch_archive(v1.clone(), std::slice::from_ref(w1))
        .send()
        .await
        .expect("batch_archive");
    client
        .wallets()
        .batch_unarchive(v1.clone(), std::slice::from_ref(w1))
        .send()
        .await
        .expect("batch_unarchive");

    let addr = client
        .wallets()
        .get_address(v1.clone(), w1.clone(), utilars::AddressId::new("addr-0"))
        .await
        .expect("get address");
    assert!(addr.address.is_some());
    let abatch = client
        .wallets()
        .batch_get_addresses(v1.clone(), w1.clone(), &[utilars::AddressId::new("addr-0")])
        .await
        .expect("batch_get addresses");
    assert_eq!(abatch.len(), 1);
}

async fn verify_v2_balances_and_utxos_surface(
    client: &utilars::UtilaClient,
    base: &str,
    http: &utilars::reqwest::Client,
    v1: &VaultId,
    w1: &WalletId,
) {
    let wb = client
        .balances()
        .query_wallet_balances(v1.clone(), w1.clone())
        .send()
        .await
        .expect("wallet balances");
    assert_eq!(wb.balances.len(), 1);
    let ab = client
        .balances()
        .query_wallet_address_balances(v1.clone(), w1.clone(), utilars::AddressId::new("addr-0"))
        .send()
        .await
        .expect("addr balances");
    assert_eq!(ab.balances.len(), 1);
    assert_eq!(
        http.post(format!("{base}/_test/utxos"))
            .json(&json!({
                "vaultId": "v1",
                "walletId": "w1",
                "addressId": "addr-1",
                "network": "networks/bitcoin-mainnet",
                "txHash": "0xbtc_utxo",
                "vout": 0,
                "value": "0.25"
            }))
            .send()
            .await
            .expect("seed utxo")
            .status()
            .as_u16(),
        201
    );
    let utxos = client
        .balances()
        .query_wallet_utxos(v1.clone(), w1.clone(), NetworkId::new("bitcoin-mainnet"))
        .send()
        .await
        .expect("utxos");
    assert_eq!(utxos.utxos.len(), 1);
}

async fn verify_v2_tx_variants_and_voting(
    client: &utilars::UtilaClient,
    base: &str,
    http: &utilars::reqwest::Client,
    v1: &VaultId,
) {
    let evm_tx = client
        .transactions()
        .evm(
            v1.clone(),
            EvmTransaction {
                network: NetworkId::new("ethereum-mainnet"),
                from_address: "0x111".into(),
                to: Some("0x222".into()),
                value: None,
                data: None,
                publish: None,
            },
        )
        .send()
        .await
        .expect("evm tx");
    let evm_id = evm_tx
        .transaction
        .as_ref()
        .expect("tx")
        .name
        .as_ref()
        .expect("ref")
        .transaction
        .clone();

    let _ = client
        .transactions()
        .publish(v1.clone(), evm_id.clone())
        .await
        .expect("publish");
    let replaced = client
        .transactions()
        .replace(v1.clone(), evm_id.clone(), ReplacementType::Accelerate)
        .note("faster")
        .send()
        .await
        .expect("replace");
    let replaced_id = replaced
        .name
        .as_ref()
        .expect("replaced ref")
        .transaction
        .clone();
    assert_ne!(replaced_id.as_str(), evm_id.as_str());
    assert_eq!(replaced.state, Some(utilars::TransactionState::Published));
    let orig_after_replace = client
        .transactions()
        .get(v1.clone(), evm_id.clone())
        .await
        .expect("get orig");
    assert_eq!(
        orig_after_replace.state,
        Some(utilars::TransactionState::Canceled)
    );
    let set_note = http
        .post(format!(
            "{base}/v2/vaults/v1/transactions/{}:setNote",
            replaced_id.as_str()
        ))
        .header("authorization", "Bearer any")
        .json(&json!({ "note": "updated" }))
        .send()
        .await
        .expect("setNote");
    assert_eq!(set_note.status().as_u16(), 200);

    let _ = client
        .transactions()
        .evm_personal_sign(
            v1.clone(),
            EvmPersonalSign {
                from_address: "0x111".into(),
                message: Some("hello".into()),
                message_hex: None,
            },
        )
        .send()
        .await
        .expect("personal sign");
    let _ = client
        .transactions()
        .evm_typed_data(
            v1.clone(),
            EvmTypedData {
                from_address: "0x111".into(),
                message: "{}".into(),
            },
        )
        .send()
        .await
        .expect("typed data");
    verify_v2_delegation_and_deny(client, v1).await;
}

async fn verify_v2_delegation_and_deny(client: &utilars::UtilaClient, v1: &VaultId) {
    let del = client
        .transactions()
        .evm_account_delegation(
            v1.clone(),
            EvmAccountDelegation {
                from_address: "0x111".into(),
                contract_address: "0x222".into(),
                chain_id: Some("1".into()),
                nonce: Some("0".into()),
                offset_nonce: None,
            },
        )
        .send()
        .await
        .expect("delegation");
    let del_id = del
        .transaction
        .as_ref()
        .expect("tx")
        .name
        .as_ref()
        .expect("ref")
        .transaction
        .clone();
    let denied = client
        .transactions()
        .vote(v1.clone(), del_id.as_str(), Vote::Deny)
        .await
        .expect("deny vote");
    assert_eq!(denied.as_deref(), Some("DECLINED"));
}

#[tokio::test]
async fn v2_remaining_endpoints_and_tx_variants() {
    let server = TestServer::start().await.expect("start");
    let _ = server.seed(&seed_with_btc_and_eth()).await.expect("seed");
    let client = server.client();
    let base = server.base_url();
    let http = utilars::reqwest::Client::new();
    let v1 = VaultId::new("v1");
    let w1 = WalletId::new("w1");

    verify_v2_wallets_and_balances_surface(client, base, &http, &v1, &w1).await;
    verify_v2_balances_and_utxos_surface(client, base, &http, &v1, &w1).await;

    // Exercise 501 custom verb fallbacks on vault, wallet, address, tx, and txRequest
    for path in [
        "/v2/vaults/v1:unknownVerb",
        "/v2/vaults/v1/wallets/w1:deriveContextHash",
        "/v2/vaults/v1/wallets/w1/addresses/addr-0:unknownVerb",
        "/v2/vaults/v1/transactions/tx1:unknownVerb",
        "/v2/vaults/v1/transactionRequests/req1:unknownVerb",
    ] {
        let resp = http
            .post(format!("{base}{path}"))
            .header("authorization", "Bearer any")
            .json(&json!({}))
            .send()
            .await
            .expect("501 verb");
        assert!(matches!(resp.status().as_u16(), 501 | 400 | 422));
    }
    let _refreshed = client
        .balances()
        .refresh_asset_address_balance(
            v1.clone(),
            AssetId::new("native.ethereum-mainnet"),
            "0x1111111111111111111111111111111111111111",
        )
        .await
        .expect("refresh");

    // Estimate fee + simulate + raw/message tx kinds + publish/replace/setNote + deny vote
    let fee = client
        .transactions()
        .estimate_fee(
            v1.clone(),
            utilars::TransactionDetails::Evm(EvmTransaction {
                network: NetworkId::new("ethereum-mainnet"),
                from_address: "0x111".into(),
                to: Some("0x222".into()),
                value: None,
                data: None,
                publish: None,
            }),
        )
        .send()
        .await
        .expect("estimate fee");
    assert_eq!(fee.total_fee.as_deref(), Some("420000000000000"));
    assert_eq!(
        fee.evm_fee.as_ref().and_then(|e| e.gas_used.as_deref()),
        Some("21000")
    );

    let sim_resp = http
        .post(format!("{base}/v2/vaults/v1/transactions:simulate"))
        .header("authorization", "Bearer any")
        .json(&json!({}))
        .send()
        .await
        .expect("simulate");
    assert_eq!(sim_resp.status().as_u16(), 200);

    let _ = server
        .patch_config(&ConfigPatch {
            vault_id: Some("v1".into()),
            tx_mode: Some(TxMode::Manual),
            ..ConfigPatch::default()
        })
        .await
        .expect("manual");

    verify_v2_tx_variants_and_voting(client, base, &http, &v1).await;
}
