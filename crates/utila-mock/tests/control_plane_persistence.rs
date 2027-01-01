//! Persistence, startup hydration, domain fault, and edge-case integration tests for `utila-mock`.

#![forbid(clippy::too_many_lines)]

use axum::http::StatusCode;
use axum::routing::post;
use axum::Router;
use rust_decimal::dec;
use serde_json::{json, Value};
use utila_mock::api::control::{SeedExternalBalance, SeedRequest, SeedVault, SeedWallet};
use utila_mock::config::{AmlAction, AmlRules, AssetAmount, ConfigPatch, TxMode};
use utila_mock::faults::{CreateFaultRequest, FaultAction, FaultMatch};
use utila_mock::webhooks::WebhookDeliveryStatus;
use utila_mock::TestServer;
use utilars::wire::V2TransactionStateEnum;
use utilars::{AssetId, BatchAssetTransfer, BatchDestination, VaultId};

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
                    asset: utilars::AssetId::ETH,
                    amount: "50".into(),
                    frozen: None,
                }],
            }],
            config: None,
        }],
        ..SeedRequest::default()
    }
}

fn two_vault_seed() -> SeedRequest {
    let mut seed = seed_with_btc_and_eth();
    seed.vaults.push(SeedVault {
        id: Some("v2".into()),
        display_name: "Second Vault".into(),
        wallets: vec![SeedWallet {
            id: Some("w2".into()),
            display_name: "V2 Wallet".into(),
            external: false,
            archived: false,
            networks: vec!["networks/ethereum-mainnet".into()],
            addresses: vec![],
            balances: vec![AssetAmount {
                asset: utilars::AssetId::ETH,
                amount: "10".into(),
                frozen: None,
            }],
        }],
        config: Some(ConfigPatch {
            tx_mode: Some(TxMode::Manual),
            pause_at_state: Some(V2TransactionStateEnum::Signed),
            ..ConfigPatch::default()
        }),
    });
    seed.external_balances.push(SeedExternalBalance {
        address: "0xseeded_ext".into(),
        balances: vec![AssetAmount {
            asset: utilars::AssetId::ETH,
            amount: "5".into(),
            frozen: None,
        }],
    });
    seed
}

fn eth_transfer(
    source: impl Into<String>,
    dest: &str,
    amount: rust_decimal::Decimal,
) -> utilars::AssetTransfer {
    utilars::AssetTransfer {
        asset: "native.ethereum-mainnet".into(),
        source: source.into().into(),
        destination: dest.into(),
        amount,
        memo: None,
        sponsor: None,
        pay_fee_from_amount: None,
        stellar_memo: None,
        xrpl_destination_tag: None,
    }
}

#[tokio::test]
async fn sqlite_file_persists_webhooks_deliveries_and_faults_across_restart() {
    let tmp = std::env::temp_dir().join(format!(
        "utila-mock-persist-{}.sqlite",
        uuid::Uuid::new_v4().simple()
    ));
    let db_url = format!("sqlite://{}", tmp.display());
    {
        let server = TestServer::builder()
            .db_url(db_url.clone())
            .start()
            .await
            .expect("start file db");
        let base = server.base_url();
        let http = utilars::reqwest::Client::new();
        let _ = server.seed(&seed_with_btc_and_eth()).await.expect("seed");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let recv_addr = listener.local_addr().expect("addr");
        let recv_task = tokio::spawn(async move {
            let app = Router::new().route("/hook", post(|| async { StatusCode::OK }));
            drop(axum::serve(listener, app).await);
        });

        let _ = http
            .post(format!("{base}/_test/webhooks"))
            .json(&json!({ "url": format!("http://{recv_addr}/hook"), "vaultId": "v1" }))
            .send()
            .await
            .expect("add wh");
        let _ = server
            .faults
            .add(
                CreateFaultRequest {
                    match_rule: FaultMatch {
                        vault_id: Some("v1".into()),
                        ..FaultMatch::default()
                    },
                    action: FaultAction::WebhookDrop,
                    remaining: Some(1),
                },
                &server.clock,
            )
            .await;

        let _ = server
            .client()
            .wallets()
            .create(VaultId::new("v1"), "Trigger Drop")
            .send()
            .await
            .expect("create wallet");
        let dropped = server.webhooks.list_deliveries(
            Some("v1"),
            Some("WALLET_CREATED"),
            None,
            Some(WebhookDeliveryStatus::Dropped),
        );
        assert_eq!(dropped.len(), 1);
        assert!(dropped[0].webhook_id.is_some());

        let replay = http
            .post(format!(
                "{base}/_test/webhooks/deliveries/{}/replay",
                dropped[0].id
            ))
            .send()
            .await
            .expect("replay dropped");
        assert_eq!(replay.status().as_u16(), 200);

        let replay_404 = http
            .post(format!("{base}/_test/webhooks/deliveries/missing/replay"))
            .send()
            .await
            .expect("replay 404");
        assert_eq!(replay_404.status().as_u16(), 404);
        let err_body: Value = replay_404.json().await.expect("err json");
        assert_eq!(
            err_body.get("code").and_then(Value::as_str),
            Some("NOT_FOUND")
        );
        recv_task.abort();
    }
    {
        let server2 = TestServer::builder()
            .db_url(db_url.clone())
            .start()
            .await
            .expect("reopen file db");
        assert_eq!(server2.webhooks.list_targets().len(), 1);
        assert_eq!(
            server2
                .webhooks
                .list_deliveries(None, None, None, None)
                .len(),
            1
        );
        assert_eq!(server2.faults.list().len(), 1);
    }
    drop(std::fs::remove_file(&tmp));
}

#[tokio::test]
async fn cross_vault_sources_rejected_and_internal_transfer_settles() {
    let server = TestServer::start().await.expect("start");
    let seeded = server.seed(&two_vault_seed()).await.expect("seed");
    let w1_addr = seeded.vaults[0].wallets[0].addresses[0].address.clone();
    let w2_addr = seeded.vaults[1].wallets[0].addresses[0].address.clone();

    let _ = server
        .client()
        .transactions()
        .asset_transfer(
            VaultId::new("v1"),
            eth_transfer("vaults/v2/wallets/w2", "0xother", dec!(1)),
        )
        .send()
        .await
        .expect_err("cross-vault ref should fail");

    let _ = server
        .client()
        .transactions()
        .asset_transfer(
            VaultId::new("v1"),
            eth_transfer(w2_addr, "0xother", dec!(1)),
        )
        .send()
        .await
        .expect_err("cross-vault addr should fail");

    let internal_tx = server
        .client()
        .transactions()
        .asset_transfer(
            VaultId::new("v1"),
            eth_transfer(w1_addr, "vaults/v2/wallets/w2", dec!(2)),
        )
        .send()
        .await
        .expect("internal transfer");
    assert_eq!(
        internal_tx
            .transaction
            .as_ref()
            .and_then(|t| t.state.clone()),
        Some(utilars::webhook::TransactionState::Confirmed)
    );
    let w2_bal = server
        .store
        .get_balance("v2", "w2", "", "native.ethereum-mainnet")
        .await
        .expect("bal")
        .expect("exists");
    assert_eq!(w2_bal.amount, "12");
}

#[tokio::test]
async fn domain_faults_tx_outcome_and_tx_stall_override_lifecycle() {
    let server = TestServer::start().await.expect("start");
    let base = server.base_url();
    let http = utilars::reqwest::Client::new();
    let _ = server.seed(&seed_with_btc_and_eth()).await.expect("seed");

    assert_eq!(
        http.put(format!("{base}/_test/balances"))
            .json(&json!({
                "mode": "set",
                "vaultId": "v1",
                "walletId": "w1",
                "addressId": "addr-0",
                "asset": "assets/native.ethereum-mainnet",
                "amount": "3"
            }))
            .send()
            .await
            .expect("addr bal")
            .status()
            .as_u16(),
        200
    );

    let _ = server
        .faults
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch {
                    destination_address: Some("0xfail_dest".into()),
                    ..FaultMatch::default()
                },
                action: FaultAction::TxOutcome {
                    state: V2TransactionStateEnum::Failed,
                    error: Some("simulated gas failure".into()),
                },
                remaining: Some(1),
            },
            &server.clock,
        )
        .await;
    let failed_tx = server
        .client()
        .transactions()
        .asset_transfer(
            VaultId::new("v1"),
            eth_transfer(
                "vaults/v1/wallets/w1/addresses/addr-0",
                "0xfail_dest",
                dec!(1),
            ),
        )
        .send()
        .await
        .expect("tx outcome fault");
    assert_eq!(
        failed_tx.transaction.as_ref().and_then(|t| t.state.clone()),
        Some(utilars::webhook::TransactionState::Failed)
    );

    let _ = server
        .faults
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch {
                    destination_address: Some("0xstall_dest".into()),
                    ..FaultMatch::default()
                },
                action: FaultAction::TxStall {
                    at_state: V2TransactionStateEnum::Published,
                },
                remaining: Some(1),
            },
            &server.clock,
        )
        .await;
    let stalled_tx = server
        .client()
        .transactions()
        .asset_transfer(
            VaultId::new("v1"),
            eth_transfer("0xunknown_source", "0xstall_dest", dec!(1)),
        )
        .send()
        .await
        .expect("tx stall fault");
    assert_eq!(
        stalled_tx
            .transaction
            .as_ref()
            .and_then(|t| t.state.clone()),
        Some(utilars::webhook::TransactionState::Published)
    );
}

#[tokio::test]
async fn multi_leg_batch_transfer_enforces_aml_and_vault_pause_state() {
    let server = TestServer::start().await.expect("start");
    let _ = server.seed(&two_vault_seed()).await.expect("seed");

    let _ = server
        .patch_config(&ConfigPatch {
            vault_id: Some("v1".into()),
            aml_rules: Some(AmlRules {
                blocked_addresses: vec!["0xblocked_leg2".into()],
                action: AmlAction::Deny,
            }),
            ..ConfigPatch::default()
        })
        .await
        .expect("patch aml");
    let blocked_batch = server
        .client()
        .transactions()
        .batch_asset_transfer(
            VaultId::new("v1"),
            BatchAssetTransfer {
                asset: AssetId::new("native.ethereum-mainnet"),
                source: "vaults/v1/wallets/w1".into(),
                destinations: vec![
                    BatchDestination {
                        amount: dec!(0.5),
                        destination: "0xclean_leg1".into(),
                        note: None,
                    },
                    BatchDestination {
                        amount: dec!(0.5),
                        destination: "0xblocked_leg2".into(),
                        note: None,
                    },
                ],
            },
        )
        .send()
        .await
        .expect("batch aml");
    assert_eq!(
        blocked_batch
            .transaction
            .as_ref()
            .and_then(|t| t.state.clone()),
        Some(utilars::webhook::TransactionState::DeclinedByAmlPolicy)
    );

    let v2_tx = server
        .client()
        .transactions()
        .asset_transfer(
            VaultId::new("v2"),
            eth_transfer("vaults/v2/wallets/w2", "0xother", dec!(1)),
        )
        .send()
        .await
        .expect("v2 pause_at_state");
    assert_eq!(
        v2_tx.transaction.as_ref().and_then(|t| t.state.clone()),
        Some(utilars::webhook::TransactionState::Signed)
    );

    let v2_tx_id = v2_tx
        .transaction
        .as_ref()
        .and_then(|t| t.name.as_ref())
        .expect("tx ref")
        .transaction
        .clone();
    let tr_override = utilars::reqwest::Client::new()
        .post(format!(
            "{}/_test/transactions/v2/{}/transition",
            server.base_url(),
            v2_tx_id.as_str()
        ))
        .json(&json!({ "state": "MINED", "hash": "0xcustomhash", "blockNumber": "999" }))
        .send()
        .await
        .expect("tr override");
    assert_eq!(tr_override.status().as_u16(), 200);
}

#[tokio::test]
async fn edge_case_routes_and_archive_allow_missing() {
    let server = TestServer::start().await.expect("start");
    let base = server.base_url();
    let http = utilars::reqwest::Client::new();
    let _ = server.seed(&seed_with_btc_and_eth()).await.expect("seed");

    let arch_404 = http
        .post(format!("{base}/v2/vaults/v1/wallets/nope:archive"))
        .header("authorization", "Bearer any")
        .json(&json!({}))
        .send()
        .await
        .expect("archive 404");
    assert_eq!(arch_404.status().as_u16(), 404);
    let arch_ok = http
        .post(format!("{base}/v2/vaults/v1/wallets/nope:archive"))
        .header("authorization", "Bearer any")
        .json(&json!({ "allowMissing": true }))
        .send()
        .await
        .expect("archive allowMissing");
    assert_eq!(arch_ok.status().as_u16(), 200);

    for (method, path, expected) in [
        ("GET", "/v2/vaults/v1/wallets/w1:weird", 501),
        (
            "GET",
            "/v2/vaults/missing/assets/native.ethereum-mainnet",
            404,
        ),
        (
            "GET",
            "/v2/networks/bitcoin-mainnet/batchContracts/latest",
            404,
        ),
        ("GET", "/v2/assets:batchGet", 200),
        (
            "GET",
            "/v2/vaults/v1/wallets?orderBy=create_time&showArchived=true",
            200,
        ),
        ("GET", "/v2/vaults/v1/transactions?orderBy=create_time", 200),
        ("POST", "/v2/vaults/v1/wallets/w1", 404),
        (
            "POST",
            "/v2/vaults/v1/wallets/-/addresses/-:queryBalances",
            200,
        ),
        (
            "POST",
            "/v2/vaults/v1/wallets/-/addresses/addr-0:queryBalances",
            200,
        ),
        ("POST", "/v2/vaults/v1/wallets/w1/addresses/addr-0", 404),
        ("POST", "/v2/vaults/v1/transactions/tx1", 404),
        ("POST", "/v2/vaults/v1/transactionRequests/req1", 404),
        (
            "POST",
            "/v2/vaults/v1/transactionRequests/req1:unknownVerb",
            501,
        ),
        ("POST", "/v2/vaults/v1/transactionRequests/req1:vote", 400),
    ] {
        let req = match method {
            "GET" => http.get(format!("{base}{path}")),
            _ => http.post(format!("{base}{path}")).json(&json!({})),
        };
        let resp = req
            .header("authorization", "Bearer any")
            .send()
            .await
            .expect("edge route");
        assert_eq!(resp.status().as_u16(), expected, "path {method} {path}");
    }
    assert_eq!(
        http.post(format!("{base}/_test/transactions/v1/missing/transition"))
            .json(&json!({ "state": "MINED" }))
            .send()
            .await
            .expect("missing transition")
            .status()
            .as_u16(),
        404
    );
}

#[tokio::test]
async fn terminal_state_cancel_and_vote_guards() {
    let server = TestServer::start().await.expect("start");
    let base = server.base_url();
    let http = utilars::reqwest::Client::new();
    let _ = server.seed(&seed_with_btc_and_eth()).await.expect("seed");

    let confirmed = server
        .client()
        .transactions()
        .asset_transfer(
            VaultId::new("v1"),
            eth_transfer("vaults/v1/wallets/w1", "0xext", dec!(1)),
        )
        .send()
        .await
        .expect("confirmed tx");
    let confirmed_id = confirmed
        .transaction
        .as_ref()
        .and_then(|t| t.name.as_ref())
        .expect("confirmed ref")
        .transaction
        .clone();
    assert_eq!(
        http.post(format!(
            "{base}/v2/vaults/v1/transactions/{}:cancel",
            confirmed_id.as_str()
        ))
        .header("authorization", "Bearer any")
        .json(&json!({}))
        .send()
        .await
        .expect("cancel confirmed")
        .status()
        .as_u16(),
        412
    );
    assert_eq!(
        http.post(format!(
            "{base}/v2/vaults/v1/transactionRequests/{}:vote",
            confirmed_id.as_str()
        ))
        .header("authorization", "Bearer any")
        .json(&json!({ "vote": "APPROVE" }))
        .send()
        .await
        .expect("vote confirmed")
        .status()
        .as_u16(),
        412
    );
}

#[tokio::test]
async fn case_insensitive_external_balances_and_aip160_filter_validation() {
    let server = TestServer::start().await.expect("start");
    let base = server.base_url();
    let http = utilars::reqwest::Client::new();
    let _ = server.seed(&seed_with_btc_and_eth()).await.expect("seed");

    let _ = http
        .put(format!("{base}/_test/external/balances/0xAbCd"))
        .json(&json!({
            "mode": "credit",
            "balances": [{ "asset": "assets/native.ethereum-mainnet", "amount": "2" }]
        }))
        .send()
        .await
        .expect("ext credit 1");
    let ext_sum: Value = http
        .put(format!("{base}/_test/external/balances/0xabcd"))
        .json(&json!({
            "mode": "credit",
            "balances": [{ "asset": "assets/native.ethereum-mainnet", "amount": "3" }]
        }))
        .send()
        .await
        .expect("ext credit 2")
        .json()
        .await
        .expect("json");
    let ext_bals = ext_sum
        .get("balances")
        .and_then(Value::as_array)
        .expect("balances array");
    assert_eq!(ext_bals.len(), 1);
    assert_eq!(ext_bals[0].get("amount").and_then(Value::as_str), Some("5"));

    assert_eq!(
        http.get(format!(
            "{base}/v2/vaults/empty_vault/wallets?filter=bogusField%3D%22x%22"
        ))
        .header("authorization", "Bearer any")
        .send()
        .await
        .expect("invalid filter empty")
        .status()
        .as_u16(),
        400
    );
    assert_eq!(
        http.get(format!(
            "{base}/v2/vaults/v1/transactions?filter=state(CONFIRMED)%20OR%20unknown_fn(%22x%22)"
        ))
        .header("authorization", "Bearer any")
        .send()
        .await
        .expect("invalid filter short-circuit")
        .status()
        .as_u16(),
        400
    );
}

#[tokio::test]
async fn wildcard_utxos_batch_archive_and_prefixed_assets() {
    let server = TestServer::start().await.expect("start");
    let base = server.base_url();
    let http = utilars::reqwest::Client::new();
    let _ = server.seed(&two_vault_seed()).await.expect("seed");

    assert_eq!(
        http.post(format!("{base}/v2/vaults/v1/wallets/-:queryUTXOs"))
            .header("authorization", "Bearer any")
            .json(&json!({}))
            .send()
            .await
            .expect("wildcard utxos")
            .status()
            .as_u16(),
        200
    );
    assert_eq!(
        http.post(format!("{base}/v2/vaults/v1/wallets:batchArchive"))
            .header("authorization", "Bearer any")
            .json(&json!({ "names": ["vaults/v1/wallets/missing"] }))
            .send()
            .await
            .expect("batch archive 404")
            .status()
            .as_u16(),
        404
    );
    assert_eq!(
        http.post(format!("{base}/v2/vaults/v1/wallets:batchArchive"))
            .header("authorization", "Bearer any")
            .json(&json!({ "names": ["vaults/v1/wallets/missing"], "allowMissing": true }))
            .send()
            .await
            .expect("batch archive allowMissing")
            .status()
            .as_u16(),
        200
    );
    assert_eq!(
        http.post(format!("{base}/_test/assets"))
            .json(&json!({
                "id": "assets/prefixed.token",
                "displayName": "Prefixed",
                "symbol": "PFX",
                "network": "networks/ethereum-mainnet",
                "decimals": 6
            }))
            .send()
            .await
            .expect("prefixed asset")
            .status()
            .as_u16(),
        201
    );
    assert_eq!(
        http.get(format!("{base}/v2/assets/prefixed.token"))
            .header("authorization", "Bearer any")
            .send()
            .await
            .expect("get prefixed asset")
            .status()
            .as_u16(),
        200
    );
}

#[tokio::test]
async fn delivery_status_filters_replay_no_target_and_reset_validation() {
    let server = TestServer::start().await.expect("start");
    let base = server.base_url();
    let http = utilars::reqwest::Client::new();
    let seed = two_vault_seed();
    server.set_startup_seed(seed.clone());
    let _ = server.seed(&seed).await.expect("seed");

    assert_eq!(
        http.get(format!("{base}/_test/external/balances/0xseeded_ext"))
            .send()
            .await
            .expect("get ext bal")
            .status()
            .as_u16(),
        200
    );
    assert_eq!(
        http.get(format!("{base}/_test/webhooks/deliveries?status=recorded"))
            .send()
            .await
            .expect("deliveries recorded")
            .status()
            .as_u16(),
        200
    );
    assert_eq!(
        http.get(format!("{base}/_test/webhooks/deliveries?status=bogus"))
            .send()
            .await
            .expect("deliveries bogus")
            .status()
            .as_u16(),
        400
    );

    let _ = server
        .client()
        .wallets()
        .create(VaultId::new("v1"), "Recorded Hook")
        .send()
        .await
        .expect("create wallet");
    let rec = server
        .webhooks
        .list_deliveries(None, None, None, Some(WebhookDeliveryStatus::Recorded))
        .into_iter()
        .next()
        .expect("recorded delivery");
    assert_eq!(
        http.post(format!(
            "{base}/_test/webhooks/deliveries/{}/replay",
            rec.id
        ))
        .send()
        .await
        .expect("replay no target")
        .status()
        .as_u16(),
        412
    );

    for (query, expected) in [("?reseed=bogus", 400), ("?reseed=false", 200), ("", 200)] {
        assert_eq!(
            http.post(format!("{base}/_test/reset{query}"))
                .send()
                .await
                .expect("reset")
                .status()
                .as_u16(),
            expected
        );
    }
}

#[tokio::test]
async fn http_quorum_with_distinct_permissive_tokens() {
    let server = TestServer::start().await.expect("start");
    let _ = server.seed(&seed_with_btc_and_eth()).await.expect("seed");
    let _ = server
        .patch_config(&ConfigPatch {
            vault_id: Some("v1".into()),
            tx_mode: Some(TxMode::Manual),
            approval_quorum: Some(2),
            ..ConfigPatch::default()
        })
        .await
        .expect("quorum=2");

    let base = server.base_url();
    let http = utilars::reqwest::Client::new();
    let initiated = server
        .client()
        .transactions()
        .asset_transfer(
            VaultId::new("v1"),
            utilars::AssetTransfer {
                asset: "native.ethereum-mainnet".into(),
                source: "vaults/v1/wallets/w1".into(),
                destination: "0x000000000000000000000000000000000000beef".into(),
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
        .expect("initiate");
    let tx_id = initiated
        .transaction
        .as_ref()
        .and_then(|t| t.name.as_ref())
        .expect("ref")
        .transaction
        .clone();

    let v_alice: Value = http
        .post(format!(
            "{base}/v2/vaults/v1/transactionRequests/{}:vote",
            tx_id.as_str()
        ))
        .header("authorization", "Bearer alice")
        .json(&json!({ "vote": "APPROVE" }))
        .send()
        .await
        .expect("vote alice")
        .json()
        .await
        .expect("json");
    assert_eq!(
        v_alice.get("transactionState").and_then(Value::as_str),
        Some("AWAITING_APPROVAL")
    );
    let v_bob: Value = http
        .post(format!(
            "{base}/v2/vaults/v1/transactionRequests/{}:vote",
            tx_id.as_str()
        ))
        .header("authorization", "Bearer bob")
        .json(&json!({ "vote": "APPROVE" }))
        .send()
        .await
        .expect("vote bob")
        .json()
        .await
        .expect("json");
    assert_eq!(
        v_bob.get("transactionState").and_then(Value::as_str),
        Some("SIGNED")
    );
}

#[tokio::test]
async fn view_query_param_basic_full_and_invalid() {
    let server = TestServer::start().await.expect("start");
    let _ = server.seed(&seed_with_btc_and_eth()).await.expect("seed");
    let base = server.base_url();
    let http = utilars::reqwest::Client::new();
    let initiated = server
        .client()
        .transactions()
        .asset_transfer(
            VaultId::new("v1"),
            utilars::AssetTransfer {
                asset: "native.ethereum-mainnet".into(),
                source: "vaults/v1/wallets/w1".into(),
                destination: "0x000000000000000000000000000000000000beef".into(),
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
        .expect("initiate");
    let tx_id = initiated
        .transaction
        .as_ref()
        .and_then(|t| t.name.as_ref())
        .expect("ref")
        .transaction
        .clone();

    let w_basic: Value = http
        .get(format!("{base}/v2/vaults/v1/wallets/w1?view=BASIC"))
        .header("authorization", "Bearer any")
        .send()
        .await
        .expect("w basic")
        .json()
        .await
        .expect("json");
    assert!(w_basic
        .get("wallet")
        .and_then(|w| w.get("networks"))
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty));
    let w_full: Value = http
        .get(format!("{base}/v2/vaults/v1/wallets/w1?view=FULL"))
        .header("authorization", "Bearer any")
        .send()
        .await
        .expect("w full")
        .json()
        .await
        .expect("json");
    assert!(!w_full
        .get("wallet")
        .and_then(|w| w.get("networks"))
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty));
    let tx_basic: Value = http
        .get(format!(
            "{base}/v2/vaults/v1/transactions/{}?view=BASIC",
            tx_id.as_str()
        ))
        .header("authorization", "Bearer any")
        .send()
        .await
        .expect("tx basic")
        .json()
        .await
        .expect("json");
    assert!(tx_basic
        .get("transaction")
        .and_then(|t| t.get("transfers"))
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty));
    assert_eq!(
        http.get(format!("{base}/v2/vaults/v1/wallets?view=BOGUS"))
            .header("authorization", "Bearer any")
            .send()
            .await
            .expect("invalid view")
            .status()
            .as_u16(),
        400
    );
}
