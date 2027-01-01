//! End-to-end integration tests for `utila-mock` (over Unix domain sockets and TCP) using the
//! real `utilars::UtilaClient` and `/_test/*` control plane.

#![forbid(clippy::too_many_lines)]

use rust_decimal::dec;
use serde_json::{json, Value};
use utila_mock::api::control::{SeedRequest, SeedVault, SeedWallet};
use utila_mock::config::{AssetAmount, ConfigPatch, TxMode};
use utila_mock::engine::transactions::ExternalTransferRequest;
use utila_mock::faults::{CreateFaultRequest, FaultAction, FaultMatch};
use utila_mock::TestServer;
use utilars::webhook::{verify_with_key, Event, TransactionState, WebhookKey};
use utilars::{AssetId, AssetTransfer, NetworkId, TransactionId, VaultId, Vote, WalletId};

fn basic_seed() -> SeedRequest {
    SeedRequest {
        vaults: vec![SeedVault {
            id: Some("v1".into()),
            display_name: "Treasury Vault".into(),
            wallets: vec![
                SeedWallet {
                    id: Some("w1".into()),
                    display_name: "Hot Wallet".into(),
                    external: false,
                    archived: false,
                    networks: vec!["networks/ethereum-mainnet".into()],
                    addresses: vec![],
                    balances: vec![AssetAmount {
                        asset: AssetId::ETH,
                        amount: "10".into(),
                        frozen: None,
                    }],
                },
                SeedWallet {
                    id: Some("w-ext".into()),
                    display_name: "Watch Only".into(),
                    external: true,
                    archived: false,
                    networks: vec!["networks/ethereum-mainnet".into()],
                    addresses: vec![],
                    balances: vec![],
                },
            ],
            config: None,
        }],
        ..SeedRequest::default()
    }
}

#[cfg(unix)]
async fn verify_uds_catalog_wallets_and_balances(client: &utilars::UtilaClient, v1: &VaultId) {
    // Vaults
    let vaults = client.vaults().list().send().await.expect("list vaults");
    assert_eq!(vaults.vaults.len(), 1);
    let vault = client.vaults().get(v1.clone()).await.expect("get vault");
    assert_eq!(vault.display_name.as_deref(), Some("Treasury Vault"));

    // Networks & Assets
    let nets = client
        .networks()
        .list()
        .send()
        .await
        .expect("list networks");
    assert!(nets
        .networks
        .iter()
        .any(|n| n.name.to_string() == "networks/ethereum-mainnet"));
    let net = client
        .networks()
        .get(NetworkId::new("ethereum-mainnet"))
        .await
        .expect("get network");
    assert_eq!(net.display_name.as_deref(), Some("Ethereum"));
    let bc = client
        .networks()
        .latest_batch_contract(NetworkId::new("ethereum-mainnet"))
        .await
        .expect("batch contract");
    assert!(bc.address.as_deref().is_some_and(|a| a.starts_with("0x")));
    let eth = client
        .assets()
        .get(AssetId::new("native.ethereum-mainnet"))
        .await
        .expect("get asset");
    assert_eq!(eth.symbol, "ETH");

    // Wallets & Addresses
    let created_w = client
        .wallets()
        .create(v1.clone(), "Ops Wallet")
        .network(NetworkId::new("ethereum-mainnet"))
        .send()
        .await
        .expect("create wallet");
    assert_eq!(created_w.display_name.as_deref(), Some("Ops Wallet"));
    let created_w_id = created_w
        .name
        .as_ref()
        .expect("parsed wallet ref")
        .wallet
        .clone();
    let created_addr = client
        .wallets()
        .create_address(
            v1.clone(),
            created_w_id.clone(),
            NetworkId::new("ethereum-mainnet"),
        )
        .send()
        .await
        .expect("create address");
    assert!(created_addr
        .address
        .as_deref()
        .is_some_and(|a| a.starts_with("0x")));

    client
        .wallets()
        .archive(v1.clone(), created_w_id.clone())
        .send()
        .await
        .expect("archive wallet");
    let visible = client
        .wallets()
        .list(v1.clone())
        .send()
        .await
        .expect("list visible");
    assert!(!visible.wallets.iter().any(|w| w.name == created_w.name));
    client
        .wallets()
        .unarchive(v1.clone(), created_w_id)
        .send()
        .await
        .expect("unarchive wallet");

    // Balances (exercises GET /v2/assets:batchGet enrichment and rawValue base-unit decoding)
    let bals = client
        .balances()
        .query(v1.clone())
        .await
        .expect("query balances");
    assert_eq!(bals.len(), 1);
    let first_bal = bals.first().expect("one bal");
    assert_eq!(first_bal.asset.symbol(), Some("ETH"));
    assert_eq!(first_bal.amount.value(), 10_000_000_000_000_000_000_u128);
}

#[cfg(unix)]
async fn verify_uds_manual_vote_and_queries(
    server: &TestServer,
    client: &utilars::UtilaClient,
    v1: &VaultId,
    initiated_tx_id: &TransactionId,
) {
    let _ = server
        .patch_config(&ConfigPatch {
            vault_id: Some("v1".into()),
            tx_mode: Some(TxMode::Manual),
            ..ConfigPatch::default()
        })
        .await
        .expect("patch manual");
    let pending = client
        .transactions()
        .asset_transfer(
            v1.clone(),
            AssetTransfer {
                asset: "native.ethereum-mainnet".into(),
                source: "vaults/v1/wallets/w1".into(),
                destination: "0xother".into(),
                amount: dec!(1),
                memo: None,
                sponsor: None,
                pay_fee_from_amount: None,
                stellar_memo: None,
                xrpl_destination_tag: None,
            },
        )
        .send()
        .await
        .expect("initiate manual");
    let pending_tx_id = pending
        .transaction
        .as_ref()
        .expect("pending tx")
        .name
        .as_ref()
        .expect("parsed pending tx ref")
        .transaction
        .clone();
    let voted = client
        .transactions()
        .vote(v1.clone(), pending_tx_id.as_str(), Vote::Approve)
        .await
        .expect("vote");
    assert_eq!(voted.as_deref(), Some("SIGNED"));
    client
        .transactions()
        .cancel(v1.clone(), pending_tx_id)
        .await
        .expect("cancel");

    let aml = client
        .transactions()
        .aml_screening(v1.clone(), initiated_tx_id.clone())
        .await
        .expect("aml");
    assert_eq!(aml.provider.as_deref(), Some("CHAINALYSIS"));
    let _sim = client
        .transactions()
        .latest_simulation(v1.clone(), initiated_tx_id.clone())
        .await
        .expect("latest sim");
    let filtered = client
        .transactions()
        .list(v1.clone())
        .filter("state(CONFIRMED)")
        .send()
        .await
        .expect("list filtered");
    assert!(!filtered.transactions.is_empty());

    let batch = client
        .transactions()
        .batch_get(v1.clone(), &[TransactionId::new(initiated_tx_id.as_str())])
        .await
        .expect("batch get");
    assert_eq!(batch.len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn full_utilars_roundtrip_over_unix_domain_socket() {
    let server = TestServer::start_unix().await.expect("start_unix");
    let _: &utila_mock::engine::Engine = server.as_ref();
    let _: &utilars::UtilaClient = server.as_ref();
    let _: &utila_mock::db::Store = server.as_ref();
    let _: &utila_mock::faults::FaultRegistry = server.as_ref();
    let _: &utila_mock::webhooks::WebhookDispatcher = server.as_ref();
    let seeded = server.seed(&basic_seed()).await.expect("seed");
    assert_eq!(seeded.vaults.len(), 1);
    let client = server.client();
    let v1 = VaultId::new("v1");

    verify_uds_catalog_wallets_and_balances(client, &v1).await;

    // Transactions: initiate -> auto CONFIRMED -> verify webhook signature
    let initiated = client
        .transactions()
        .asset_transfer(
            v1.clone(),
            AssetTransfer {
                asset: "native.ethereum-mainnet".into(),
                source: "vaults/v1/wallets/w1".into(),
                destination: "0xexternal_dest".into(),
                amount: dec!(2.5),
                memo: None,
                sponsor: None,
                pay_fee_from_amount: None,
                stellar_memo: None,
                xrpl_destination_tag: None,
            },
        )
        .send()
        .await
        .expect("initiate transfer");
    let initiated_tx_id = initiated
        .transaction
        .as_ref()
        .expect("initiated tx")
        .name
        .as_ref()
        .expect("parsed tx ref")
        .transaction
        .clone();
    let tx = client
        .transactions()
        .get(v1.clone(), initiated_tx_id.clone())
        .await
        .expect("get tx");
    assert_eq!(tx.state, Some(TransactionState::Confirmed));

    let deliveries =
        server
            .webhooks
            .list_deliveries(Some("v1"), Some("TRANSACTION_STATE_UPDATED"), None, None);
    let last = deliveries.last().expect("at least one delivery");
    let key = WebhookKey::from_pem(server.webhooks.public_key_pem()).expect("webhook key");
    let raw = serde_json::to_vec(&last.payload).expect("serialize payload");
    let verified = verify_with_key(&raw, &last.signature_header, &key).expect("verify sig");
    let event = Event::parse(verified).expect("parse event");
    assert!(matches!(
        event,
        Event::TransactionStateUpdated {
            new_state: TransactionState::Confirmed,
            ..
        }
    ));

    let w1_addr = seeded
        .vaults
        .first()
        .and_then(|v| v.wallets.first())
        .and_then(|w| w.addresses.first())
        .expect("w1 address")
        .address
        .clone();
    let dep = server
        .external_transfer(&ExternalTransferRequest {
            from_address: "0xsender".into(),
            to_address: w1_addr,
            asset: AssetId::ETH,
            amount: "1.5".into(),
            tx_hash: None,
            memo: None,
            target_state: None,
        })
        .await
        .expect("external deposit");
    assert!(dep.transaction_name.is_some());

    verify_uds_manual_vote_and_queries(&server, client, &v1, &initiated_tx_id).await;
}

async fn verify_health_seed_and_http_faults(
    server: &TestServer,
    base: &str,
    http: &utilars::reqwest::Client,
) {
    let h: Value = http
        .get(format!("{base}/healthz"))
        .send()
        .await
        .expect("healthz")
        .json()
        .await
        .expect("json");
    assert_eq!(h.get("status").and_then(Value::as_str), Some("ok"));

    let info: Value = http
        .get(format!("{base}/_test/info"))
        .send()
        .await
        .expect("info")
        .json()
        .await
        .expect("json");
    assert!(info
        .get("webhookPublicKeyPem")
        .and_then(Value::as_str)
        .is_some_and(|p| p.contains("BEGIN PUBLIC KEY")));

    let seed_resp = http
        .post(format!("{base}/_test/seed"))
        .json(&basic_seed())
        .send()
        .await
        .expect("seed");
    assert_eq!(seed_resp.status().as_u16(), 201);

    let gas_resp = http
        .get(format!("{base}/v2/vaults/v1/gasStations"))
        .header("authorization", "Bearer any")
        .send()
        .await
        .expect("gasStations");
    assert_eq!(gas_resp.status().as_u16(), 501);

    let _rule = server
        .faults
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch {
                    method: Some("GET".into()),
                    path_pattern: Some("/v2/vaults".into()),
                    ..FaultMatch::default()
                },
                action: FaultAction::Http {
                    status: Some(429),
                    code: Some(8),
                    message: Some("slow down".into()),
                    delay_ms: 0,
                },
                remaining: Some(1),
            },
            &server.clock,
        )
        .await;
    let r429 = http
        .get(format!("{base}/v2/vaults"))
        .header("authorization", "Bearer any")
        .send()
        .await
        .expect("429");
    assert_eq!(r429.status().as_u16(), 429);
    let r200 = http
        .get(format!("{base}/v2/vaults"))
        .header("authorization", "Bearer any")
        .send()
        .await
        .expect("200");
    assert_eq!(r200.status().as_u16(), 200);
}

async fn verify_concurrent_idempotent_initiate(server: &TestServer) {
    let c1 = server.client();
    let c2 = server.client();
    let req_body = || AssetTransfer {
        asset: "native.ethereum-mainnet".into(),
        source: "vaults/v1/wallets/w1".into(),
        destination: "0xrace_dest".into(),
        amount: dec!(4),
        memo: None,
        sponsor: None,
        pay_fee_from_amount: None,
        stellar_memo: None,
        xrpl_destination_tag: None,
    };
    let (res1, res2) = tokio::join!(
        c1.transactions()
            .asset_transfer(VaultId::new("v1"), req_body())
            .request_id("concurrent-idem-1")
            .send(),
        c2.transactions()
            .asset_transfer(VaultId::new("v1"), req_body())
            .request_id("concurrent-idem-1")
            .send(),
    );
    let t1 = res1.expect("tx1").transaction.expect("t1");
    let t2 = res2.expect("tx2").transaction.expect("t2");
    assert_eq!(t1.name, t2.name);
    let bal_after = server
        .store
        .get_balance("v1", "w1", "", "native.ethereum-mainnet")
        .await
        .expect("bal")
        .expect("exists");
    assert_eq!(bal_after.amount, "6");

    let _ = WalletId::new("w1");
}

#[tokio::test]
async fn control_plane_http_endpoints_faults_and_501_fallback() {
    let server = TestServer::start().await.expect("start tcp");
    let base = server.base_url();
    let http = utilars::reqwest::Client::new();

    verify_health_seed_and_http_faults(&server, base, &http).await;

    // Wildcard wallet address lookup + external balances endpoint
    let wild = http
        .get(format!("{base}/v2/vaults/v1/wallets/-/addresses"))
        .header("authorization", "Bearer any")
        .send()
        .await
        .expect("wildcard");
    assert_eq!(wild.status().as_u16(), 200);

    let set_ext = http
        .put(format!("{base}/_test/external/balances/0xabc"))
        .json(&json!({
            "mode": "set",
            "balances": [{ "asset": "assets/native.ethereum-mainnet", "amount": "42" }]
        }))
        .send()
        .await
        .expect("set ext");
    assert_eq!(set_ext.status().as_u16(), 200);
    let ext_body: Value = set_ext.json().await.expect("json");
    assert_eq!(
        ext_body
            .get("balances")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|b| b.get("amount"))
            .and_then(Value::as_str),
        Some("42")
    );

    // POST /_test/reset?reseed=true restores startup seed & initial config
    server.set_startup_seed(basic_seed());
    let _ = server
        .patch_config(&ConfigPatch {
            tx_mode: Some(TxMode::Manual),
            ..ConfigPatch::default()
        })
        .await
        .expect("patch global manual");
    let reset = http
        .post(format!("{base}/_test/reset?reseed=true"))
        .send()
        .await
        .expect("reset");
    assert_eq!(reset.status().as_u16(), 200);
    assert_eq!(server.global_config().tx_mode, TxMode::Auto);
    let wallets = server
        .client()
        .wallets()
        .list(VaultId::new("v1"))
        .send()
        .await
        .expect("reseeded wallets after reset");
    assert_eq!(wallets.wallets.len(), 2);

    // Vault-scoped HTTP fault matches only that vault
    let _vfault = server
        .faults
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch {
                    vault_id: Some("v1".into()),
                    ..FaultMatch::default()
                },
                action: FaultAction::Http {
                    status: Some(503),
                    code: Some(14),
                    message: Some("vault maintenance".into()),
                    delay_ms: 0,
                },
                remaining: Some(1),
            },
            &server.clock,
        )
        .await;
    let r503 = http
        .get(format!("{base}/v2/vaults/v1/wallets"))
        .header("authorization", "Bearer any")
        .send()
        .await
        .expect("vault fault");
    assert_eq!(r503.status().as_u16(), 503);

    verify_concurrent_idempotent_initiate(&server).await;
}

#[tokio::test]
async fn refresh_balance_by_address_permissive_jwt_and_unreachable_webhook() {
    use base64::Engine as _;

    let server = TestServer::start().await.expect("start");
    let seeded = server.seed(&basic_seed()).await.expect("seed");
    let eth_addr = seeded.vaults[0].wallets[0].addresses[0].address.clone();
    let base = server.base_url();
    let http = utilars::reqwest::Client::new();

    // Missing `:action` on POST /v2/vaults/{vaultId} returns 404.
    assert_eq!(
        http.post(format!("{base}/v2/vaults/v1"))
            .header("authorization", "Bearer any")
            .send()
            .await
            .expect("no colon")
            .status()
            .as_u16(),
        404
    );

    // refreshAssetAddressBalance with an existing address and an unknown address.
    for addr in [
        eth_addr.as_str(),
        "0x0000000000000000000000000000000000000000",
    ] {
        assert_eq!(
            http.post(format!("{base}/v2/vaults/v1:refreshAssetAddressBalance"))
                .header("authorization", "Bearer any")
                .json(&serde_json::json!({
                    "asset": "assets/native.ethereum-mainnet",
                    "address": addr
                }))
                .send()
                .await
                .expect("refresh by addr")
                .status()
                .as_u16(),
            200
        );
    }

    // Unverified 3-part JWT in permissive mode extracts `sub` as the caller identity.
    let hdr = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(r#"{"alg":"none"}"#);
    let pay = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(r#"{"sub":"jwt-voter"}"#);
    let jwt = format!("{hdr}.{pay}.sig");
    assert_eq!(
        http.get(format!("{base}/v2/vaults/v1"))
            .header("authorization", format!("Bearer {jwt}"))
            .send()
            .await
            .expect("jwt permissive")
            .status()
            .as_u16(),
        200
    );

    // Unreachable webhook target records a Failed delivery with http_status=None.
    let _ = server
        .webhooks
        .add_target(
            utila_mock::webhooks::CreateWebhookRequest {
                url: "http://127.0.0.1:1/unreachable".into(),
                vault_id: Some(VaultId::new("v1")),
                event_types: None,
                enabled: true,
            },
            &server.clock,
        )
        .await;
    let _ = server
        .client()
        .wallets()
        .create(VaultId::new("v1"), "Trigger Unreachable Hook")
        .send()
        .await
        .expect("create wallet");
    let failed = server.webhooks.list_deliveries(
        Some("v1"),
        None,
        None,
        Some(utila_mock::webhooks::WebhookDeliveryStatus::Failed),
    );
    assert!(failed.iter().any(|d| d.http_status.is_none()));
}
