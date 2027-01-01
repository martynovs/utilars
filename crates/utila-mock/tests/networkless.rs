//! Comprehensive network-less (`TestServer::start_unix()`) test suite.
//!
//! Opens **zero TCP sockets** — every request from `utilars::UtilaClient` travels over a
//! per-test Unix domain socket, making the entire suite safe under `--network=none` sandboxes
//! and parallel test runners.

#![forbid(clippy::too_many_lines)]
#![cfg(unix)]

use std::sync::Arc;

use chrono::{Duration, Utc};
use rsa::pkcs8::{DecodePrivateKey as _, EncodePublicKey as _, LineEnding};
use rsa::RsaPrivateKey;
use rust_decimal::dec;
use utila_mock::api::control::{SeedExternalBalance, SeedRequest, SeedVault, SeedWallet};
use utila_mock::auth::AuthConfig;
use utila_mock::config::{
    AssetAmount, Clock, ConfigPatch, FakeClock, TxMode, DEFAULT_JWT_AUDIENCE,
};
use utila_mock::engine::transactions::ExternalTransferRequest;
use utila_mock::TestServer;
use utilars::webhook::TransactionState;
use utilars::wire::V2TransactionStateEnum;
use utilars::{AssetTransfer, VaultId};

const TEST_RSA_PEM: &str = include_str!("../../utilars/tests/test_key.pem");
const ETH_BARE: utila_mock::AssetId = utila_mock::AssetId::ETH;

fn treasury_and_external_seed() -> SeedRequest {
    SeedRequest {
        vaults: vec![SeedVault {
            id: Some("v1".into()),
            display_name: "Treasury".into(),
            wallets: vec![
                SeedWallet {
                    id: Some("hot".into()),
                    display_name: "Hot Custodial".into(),
                    external: false,
                    archived: false,
                    networks: vec!["networks/ethereum-mainnet".into()],
                    addresses: vec![],
                    balances: vec![AssetAmount {
                        asset: ETH_BARE,
                        amount: "25".into(),
                        frozen: None,
                    }],
                },
                SeedWallet {
                    id: Some("watch".into()),
                    display_name: "Watch-Only External".into(),
                    external: true,
                    archived: false,
                    networks: vec!["networks/ethereum-mainnet".into()],
                    addresses: vec![],
                    balances: vec![AssetAmount {
                        asset: ETH_BARE,
                        amount: "10".into(),
                        frozen: None,
                    }],
                },
            ],
            config: None,
        }],
        external_balances: vec![SeedExternalBalance {
            address: "0xAbCd000000000000000000000000000000000001".into(),
            balances: vec![AssetAmount {
                asset: ETH_BARE,
                amount: "40".into(),
                frozen: None,
            }],
        }],
        ..SeedRequest::default()
    }
}

async fn assert_ext_and_watch(
    server: &TestServer,
    ext_addr: &str,
    expected_ext: &str,
    expected_watch: &str,
) {
    assert_eq!(
        server
            .store
            .get_external_balance(ext_addr, &ETH_BARE)
            .await
            .expect("ext")
            .expect("exists")
            .amount,
        expected_ext
    );
    assert_eq!(
        server
            .store
            .get_balance("v1", "watch", "", &ETH_BARE)
            .await
            .expect("watch")
            .expect("exists")
            .amount,
        expected_watch
    );
}

async fn verify_watch_only_manual_deposits(
    server: &TestServer,
    ext_addr_lower: &str,
    watch_addr: &str,
) {
    let _ = server
        .patch_config(&ConfigPatch {
            vault_id: Some("v1".into()),
            tx_mode: Some(TxMode::Manual),
            ..ConfigPatch::default()
        })
        .await
        .expect("manual mode");

    let pending_dep = server
        .external_transfer(&ExternalTransferRequest {
            from_address: ext_addr_lower.into(),
            to_address: watch_addr.into(),
            asset: ETH_BARE,
            amount: "7".into(),
            tx_hash: None,
            memo: None,
            target_state: Some(V2TransactionStateEnum::Published),
        })
        .await
        .expect("pending watch deposit");
    assert_eq!(pending_dep.state, V2TransactionStateEnum::Published);
    let pending_id = pending_dep
        .transaction_name
        .as_deref()
        .and_then(|n| n.rsplit('/').next())
        .expect("tx id");
    server
        .transition_transaction(
            "v1",
            pending_id,
            V2TransactionStateEnum::Canceled,
            None,
            None,
            None,
        )
        .await
        .expect("cancel pending deposit");
    assert_ext_and_watch(server, ext_addr_lower, "35", "10").await;

    let confirm_dep = server
        .external_transfer(&ExternalTransferRequest {
            from_address: ext_addr_lower.into(),
            to_address: watch_addr.into(),
            asset: ETH_BARE,
            amount: "4".into(),
            tx_hash: None,
            memo: None,
            target_state: Some(V2TransactionStateEnum::Published),
        })
        .await
        .expect("second watch deposit");
    assert_eq!(confirm_dep.state, V2TransactionStateEnum::Published);
    let confirm_id = confirm_dep
        .transaction_name
        .as_deref()
        .and_then(|n| n.rsplit('/').next())
        .expect("tx id");
    server
        .transition_transaction(
            "v1",
            confirm_id,
            V2TransactionStateEnum::Confirmed,
            None,
            None,
            None,
        )
        .await
        .expect("confirm watch deposit");
    assert_ext_and_watch(server, ext_addr_lower, "31", "14").await;
}

async fn verify_external_to_external_transfers(server: &TestServer, ext_addr_lower: &str) {
    let ext2 = "0x0000000000000000000000000000000000000002";
    let unconfirmed_ext = server
        .external_transfer(&ExternalTransferRequest {
            from_address: ext_addr_lower.into(),
            to_address: ext2.into(),
            asset: ETH_BARE,
            amount: "5".into(),
            tx_hash: None,
            memo: None,
            target_state: Some(V2TransactionStateEnum::Published),
        })
        .await
        .expect("unconfirmed ext-to-ext");
    assert!(unconfirmed_ext.transaction_name.is_none());
    assert!(server
        .store
        .get_external_balance(ext2, &ETH_BARE)
        .await
        .expect("ext2")
        .is_none());

    let confirmed_ext = server
        .external_transfer(&ExternalTransferRequest {
            from_address: ext_addr_lower.into(),
            to_address: ext2.into(),
            asset: ETH_BARE,
            amount: "5".into(),
            tx_hash: None,
            memo: None,
            target_state: Some(V2TransactionStateEnum::Confirmed),
        })
        .await
        .expect("confirmed ext-to-ext");
    assert!(confirmed_ext.transaction_name.is_none());
    assert_eq!(
        server
            .store
            .get_external_balance(ext_addr_lower, &ETH_BARE)
            .await
            .expect("ext1")
            .expect("exists")
            .amount,
        "26"
    );
    assert_eq!(
        server
            .store
            .get_external_balance(ext2, &ETH_BARE)
            .await
            .expect("ext2")
            .expect("exists")
            .amount,
        "5"
    );
}

async fn verify_watch_only_filter_and_rejection(client: &utilars::UtilaClient, v1: &VaultId) {
    let ext_only = client
        .wallets()
        .list(v1.clone())
        .filter("external")
        .send()
        .await
        .expect("list external");
    assert_eq!(ext_only.wallets.len(), 1);
    assert_eq!(
        ext_only
            .wallets
            .first()
            .and_then(|w| w.display_name.as_deref()),
        Some("Watch-Only External")
    );
    let custodial_only = client
        .wallets()
        .list(v1.clone())
        .filter("-external")
        .send()
        .await
        .expect("list custodial");
    assert_eq!(custodial_only.wallets.len(), 1);

    let watch_err = client
        .transactions()
        .asset_transfer(
            v1.clone(),
            AssetTransfer {
                asset: ETH_BARE,
                source: "vaults/v1/wallets/watch".into(),
                destination: "0x000000000000000000000000000000000000dead".into(),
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
        .expect_err("watch-only cannot initiate");
    assert!(watch_err.to_string().contains("watch-only"));
}

#[tokio::test]
async fn external_wallets_and_counterparty_flows_over_uds() {
    let server = TestServer::start_unix().await.expect("start_unix");
    let seeded = server
        .seed(&treasury_and_external_seed())
        .await
        .expect("seed");
    let client = server.client();
    let v1 = VaultId::new("v1");

    let hot_addr = seeded
        .vaults
        .first()
        .and_then(|v| v.wallets.first())
        .and_then(|w| w.addresses.first())
        .expect("hot addr")
        .address
        .clone();
    let watch_addr = seeded
        .vaults
        .first()
        .and_then(|v| v.wallets.get(1))
        .and_then(|w| w.addresses.first())
        .expect("watch addr")
        .address
        .clone();

    verify_watch_only_filter_and_rejection(client, &v1).await;

    // 3. Outgoing withdrawal from custodial `hot` -> non-Utila counterparty credits external ledger
    //    case-insensitively (seeded as 0xAbCd...01, credited via lowercase 0xabcd...01).
    let ext_addr_lower = "0xabcd000000000000000000000000000000000001";
    let withdrawal = client
        .transactions()
        .asset_transfer(
            v1.clone(),
            AssetTransfer {
                asset: ETH_BARE,
                source: "vaults/v1/wallets/hot".into(),
                destination: ext_addr_lower.into(),
                amount: dec!(5),
                memo: None,
                sponsor: None,
                pay_fee_from_amount: None,
                stellar_memo: None,
                xrpl_destination_tag: None,
            },
        )
        .send()
        .await
        .expect("withdraw to external");
    assert_eq!(
        withdrawal
            .transaction
            .as_ref()
            .and_then(|t| t.state.clone()),
        Some(TransactionState::Confirmed)
    );
    let ext_bal = server
        .store
        .get_external_balance(ext_addr_lower, &ETH_BARE)
        .await
        .expect("get ext bal")
        .expect("exists");
    assert_eq!(ext_bal.amount, "45"); // 40 seeded + 5 withdrawn

    // 4. Inbound deposit from external counterparty -> custodial `hot` wallet (Auto -> Confirmed).
    let dep = server
        .external_transfer(&ExternalTransferRequest {
            from_address: ext_addr_lower.into(),
            to_address: hot_addr.clone(),
            asset: ETH_BARE,
            amount: "10".into(),
            tx_hash: None,
            memo: Some("inbound deposit".into()),
            target_state: None,
        })
        .await
        .expect("inbound deposit");
    assert!(dep.transaction_name.is_some());
    assert_eq!(dep.state, V2TransactionStateEnum::Confirmed);

    // Hot wallet: 25 - 5 + 10 = 30 ETH; external sender: 45 - 10 = 35 ETH.
    let hot_bal = server
        .store
        .get_balance("v1", "hot", "", &ETH_BARE)
        .await
        .expect("hot bal")
        .expect("exists");
    assert_eq!(hot_bal.amount, "30");
    let ext_bal = server
        .store
        .get_external_balance(ext_addr_lower, &ETH_BARE)
        .await
        .expect("ext bal")
        .expect("exists");
    assert_eq!(ext_bal.amount, "35");

    verify_watch_only_manual_deposits(&server, ext_addr_lower, &watch_addr).await;
    verify_external_to_external_transfers(&server, ext_addr_lower).await;
}

#[tokio::test]
async fn parallel_isolated_uds_servers_and_socket_cleanup_on_drop() {
    let (s1, s2, s3, s4) = tokio::join!(
        TestServer::start_unix(),
        TestServer::start_unix(),
        TestServer::start_unix(),
        TestServer::start_unix(),
    );
    let servers = [
        s1.expect("s1"),
        s2.expect("s2"),
        s3.expect("s3"),
        s4.expect("s4"),
    ];

    let mut sock_paths = Vec::with_capacity(servers.len());
    for (idx, srv) in servers.iter().enumerate() {
        let path = srv.socket_path().expect("uds path").to_path_buf();
        assert!(
            path.exists(),
            "socket {} must exist while running",
            path.display()
        );
        sock_paths.push(path);

        let _ = srv
            .seed(&SeedRequest {
                vaults: vec![SeedVault {
                    id: Some(VaultId::new(format!("v-{idx}"))),
                    display_name: format!("Vault {idx}"),
                    wallets: vec![],
                    config: None,
                }],
                ..SeedRequest::default()
            })
            .await
            .expect("seed");
    }

    // Verify each server sees only its own vault (complete state isolation).
    for (idx, srv) in servers.iter().enumerate() {
        let list = srv.client().vaults().list().send().await.expect("list");
        assert_eq!(list.vaults.len(), 1);
        assert_eq!(
            list.vaults.first().and_then(|v| v.display_name.as_deref()),
            Some(format!("Vault {idx}")).as_deref()
        );
    }

    // Drop all servers and verify every temporary `.sock` file is removed.
    drop(servers);
    for path in sock_paths {
        assert!(
            !path.exists(),
            "socket {} leaked after Drop",
            path.display()
        );
    }
}

#[tokio::test]
async fn strict_rs256_jwt_auth_and_fake_clock_expiry_over_uds() {
    let priv_key = RsaPrivateKey::from_pkcs8_pem(TEST_RSA_PEM).expect("parse rsa");
    let pub_pem = priv_key
        .to_public_key()
        .to_public_key_pem(LineEnding::LF)
        .expect("encode pub pem");

    // utilars signs JWTs with wall-clock `Utc::now() + 1h`, so seed FakeClock at `Utc::now()`
    // first (valid), then advance by 2 hours to force expiration.
    let clock = FakeClock::new(Utc::now());

    let server = TestServer::builder()
        .clock(Arc::new(clock.clone()) as Arc<dyn Clock>)
        .auth(AuthConfig {
            strict: true,
            public_key_pem: Some(pub_pem),
            jwt_audience: DEFAULT_JWT_AUDIENCE.into(),
            jwt_subject: Some("test@mock.utilaserviceaccount.io".into()),
        })
        .start_unix()
        .await
        .expect("strict start_unix");

    let _ = server
        .seed(&treasury_and_external_seed())
        .await
        .expect("seed");

    // Valid RS256 JWT signed by UtilaClient passes strict verification over UDS.
    let vaults = server
        .client()
        .vaults()
        .list()
        .send()
        .await
        .expect("strict auth succeeds");
    assert_eq!(vaults.vaults.len(), 1);

    // Advance server clock 2 hours past the cached JWT's exp -> strict auth rejects with 401.
    clock.advance(Duration::hours(2));
    let expired_err = server
        .client()
        .vaults()
        .list()
        .send()
        .await
        .expect_err("expired JWT must fail");
    assert!(expired_err.to_string().contains("expired"));
}
