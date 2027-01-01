//! End-to-end integration test that spawns the real `utila-mock` CLI binary and drives it
//! through the `@martynovs/typespec-rust-api`-generated Rust control-plane client alongside
//! `utilars::UtilaClient`.

#![forbid(clippy::too_many_lines)]

use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Stdio};

use axum::http::StatusCode;
use axum::routing::post;
use axum::Router;
use rust_decimal::dec;
use utila_mock::control_api::client::utilamockcontrol::{
    assets_create, balances_mutate, config_get, config_update,
    external_counterparties_get_balances, external_counterparties_set_balances,
    external_counterparties_transfer, faults_clear_all, faults_create, faults_list, faults_remove,
    health_check, lifecycle_info, lifecycle_reset, lifecycle_seed, networks_create,
    transactions_control_transition, utxos_create, webhooks_create, webhooks_list,
    webhooks_list_deliveries, webhooks_remove, webhooks_replay_delivery, Client,
};
use utila_mock::control_api::client::{Error as ClientError, Reqwest};
use utila_mock::control_api::types as wire;
use utilars::webhook::TransactionState;
use utilars::{AssetTransfer, SignerSource, UtilaClient, VaultId};

const TEST_RSA_PEM: &str = include_str!("../../utilars/tests/test_key.pem");
const TEST_SERVICE_ACCOUNT: &str = "cli-test@mock.utilaserviceaccount.io";

struct SpawnedCli {
    child: Child,
    base_url: String,
}

impl SpawnedCli {
    fn spawn() -> Self {
        let bin = env!("CARGO_BIN_EXE_utila-mock");
        let child = Command::new(bin)
            .args([
                "--host",
                "127.0.0.1",
                "--port",
                "0",
                "--db",
                "sqlite::memory:",
                "--mode",
                "auto",
            ])
            .env("WEBHOOK_KEY_PEM", TEST_RSA_PEM)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn utila-mock CLI binary");

        let mut guard = Self {
            child,
            base_url: String::new(),
        };

        let stdout = guard.child.stdout.take().expect("captured stdout");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let mut base_url = None;
        for _ in 0..100 {
            line.clear();
            let n = reader.read_line(&mut line).expect("read CLI stdout");
            if n == 0 {
                break;
            }
            if let Some(rest) = line.trim().strip_prefix("utila-mock listening on ") {
                base_url = Some(rest.to_string());
                break;
            }
        }
        // Keep draining stdout in the background so the child never hits EPIPE on subsequent
        // `println!` or tracing log writes.
        let _ = std::thread::spawn(move || {
            let mut sink = std::io::sink();
            drop(std::io::copy(&mut reader, &mut sink));
        });
        guard.base_url = base_url.expect("utila-mock CLI must print listening URL");
        guard
    }
}

impl Drop for SpawnedCli {
    fn drop(&mut self) {
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

async fn verify_cli_setup_and_seeding(ctrl: &Client<Reqwest>) -> String {
    let health = ctrl
        .health_check(health_check::Request {})
        .await
        .expect("health_check");
    assert_eq!(health.status, "ok");

    let info = ctrl
        .lifecycle_info(lifecycle_info::Request {})
        .await
        .expect("lifecycle_info");
    assert_eq!(info.db_backend, wire::DbBackend::Memory);
    assert_eq!(info.tx_mode, wire::TxMode::Auto);
    assert!(!info.strict_auth);
    assert!(info.webhook_public_key_pem.contains("BEGIN PUBLIC KEY"));

    let net = ctrl
        .networks_create(networks_create::Request {
            body: wire::SeedNetwork {
                id: "optimism-mainnet".into(),
                display_name: "Optimism".into(),
                family: "EVM".into(),
                testnet: Some(false),
                caip2: Some("eip155:10".into()),
            },
        })
        .await
        .expect("networks_create");
    assert_eq!(net.id, "optimism-mainnet");

    let asset = ctrl
        .assets_create(assets_create::Request {
            body: wire::SeedAsset {
                id: "erc20.ethereum-mainnet.dai".into(),
                display_name: "Dai Stablecoin".into(),
                symbol: "DAI".into(),
                network: "networks/ethereum-mainnet".into(),
                decimals: 18,
                contract_address: Some("0x6B175474E89094C44Da98b954EedeAC495271d0F".into()),
            },
        })
        .await
        .expect("assets_create");
    assert_eq!(asset.symbol, "DAI");

    let seeded = ctrl
        .lifecycle_seed(lifecycle_seed::Request {
            body: wire::SeedRequest {
                networks: None,
                assets: None,
                vaults: Some(vec![wire::SeedVault {
                    id: Some("v1".into()),
                    display_name: "CLI Vault".into(),
                    wallets: Some(vec![wire::SeedWallet {
                        id: Some("w1".into()),
                        display_name: "CLI Hot".into(),
                        external: Some(false),
                        archived: Some(false),
                        networks: Some(vec![
                            "networks/ethereum-mainnet".into(),
                            "networks/bitcoin-mainnet".into(),
                        ]),
                        addresses: None,
                        balances: Some(vec![wire::AssetAmount {
                            asset: "assets/native.ethereum-mainnet".into(),
                            amount: "20".into(),
                            frozen: None,
                        }]),
                    }]),
                    config: None,
                }]),
                external_balances: Some(vec![wire::SeedExternalBalance {
                    address: "0x000000000000000000000000000000000000c11e".into(),
                    balances: vec![wire::AssetAmount {
                        asset: "assets/native.ethereum-mainnet".into(),
                        amount: "50".into(),
                        frozen: None,
                    }],
                }]),
                webhooks: None,
            },
        })
        .await
        .expect("lifecycle_seed");
    assert_eq!(seeded.vaults.len(), 1);
    seeded
        .vaults
        .first()
        .and_then(|v| v.wallets.first())
        .and_then(|w| w.addresses.first())
        .expect("w1 eth addr")
        .address
        .clone()
}

async fn verify_cli_config_balances_and_external(ctrl: &Client<Reqwest>, w1_eth_addr: String) {
    let gcfg = ctrl
        .config_get(config_get::Request { vault_id: None })
        .await
        .expect("config_get global");
    assert_eq!(gcfg.tx_mode, wire::TxMode::Auto);

    let vcfg = ctrl
        .config_update(config_update::Request {
            body: wire::ConfigPatch {
                vault_id: Some("v1".into()),
                tx_mode: Some(wire::TxMode::Manual),
                pause_at_state: None,
                tx_delay_ms: None,
                no_balance_check: None,
                approval_quorum: None,
                auto_decline_above: None,
                aml_rules: None,
            },
        })
        .await
        .expect("config_update");
    assert_eq!(vcfg.tx_mode, wire::TxMode::Manual);

    let bal_rec = ctrl
        .balances_mutate(balances_mutate::Request {
            body: wire::MutateBalanceRequest {
                mode: wire::BalanceMutationMode::Credit,
                vault_id: "v1".into(),
                wallet_id: "w1".into(),
                address_id: None,
                asset: "assets/native.ethereum-mainnet".into(),
                amount: "5".into(),
                frozen: None,
            },
        })
        .await
        .expect("balances_mutate");
    assert_eq!(bal_rec.amount, "25");

    let utxo = ctrl
        .utxos_create(utxos_create::Request {
            body: wire::SeedUtxoRequest {
                vault_id: "v1".into(),
                wallet_id: "w1".into(),
                address_id: "addr-1".into(),
                network: "networks/bitcoin-mainnet".into(),
                tx_hash: "0xcli_btc_utxo".into(),
                vout: 0,
                value: "0.75".into(),
                script_type: Some("BITCOIN_P2WPKH".into()),
                confirmations: Some(6),
            },
        })
        .await
        .expect("utxos_create");
    assert_eq!(utxo.tx_hash, "0xcli_btc_utxo");

    let ext_set = ctrl
        .external_counterparties_set_balances(external_counterparties_set_balances::Request {
            address: "0x000000000000000000000000000000000000c11e".into(),
            body: wire::SetExternalBalancesRequest {
                mode: Some(wire::BalanceMutationMode::Credit),
                balances: vec![wire::AssetAmount {
                    asset: "assets/native.ethereum-mainnet".into(),
                    amount: "10".into(),
                    frozen: None,
                }],
            },
        })
        .await
        .expect("set ext balances");
    assert_eq!(
        ext_set.balances.first().map(|b| b.amount.as_str()),
        Some("60")
    );

    let ext_get = ctrl
        .external_counterparties_get_balances(external_counterparties_get_balances::Request {
            address: "0x000000000000000000000000000000000000c11e".into(),
        })
        .await
        .expect("get ext balances");
    assert_eq!(
        ext_get.balances.first().map(|b| b.amount.as_str()),
        Some("60")
    );

    let dep = ctrl
        .external_counterparties_transfer(external_counterparties_transfer::Request {
            body: wire::ExternalTransferRequest {
                from_address: "0x000000000000000000000000000000000000c11e".into(),
                to_address: w1_eth_addr,
                asset: "assets/native.ethereum-mainnet".into(),
                amount: "5".into(),
                tx_hash: None,
                memo: Some("cli deposit".into()),
                target_state: Some(wire::TransactionState::CONFIRMED),
            },
        })
        .await
        .expect("external transfer");
    assert_eq!(dep.state, wire::TransactionState::CONFIRMED);
    assert!(dep.transaction_name.is_some());
}

async fn verify_cli_webhooks_and_tx_transition(ctrl: &Client<Reqwest>, utila: &UtilaClient) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind receiver");
    let recv_addr = listener.local_addr().expect("addr");
    let recv_task = tokio::spawn(async move {
        let app = Router::new().route("/hook", post(|| async { StatusCode::OK }));
        drop(axum::serve(listener, app).await);
    });

    let wh = ctrl
        .webhooks_create(webhooks_create::Request {
            body: wire::CreateWebhookRequest {
                url: format!("http://{recv_addr}/hook"),
                vault_id: Some("v1".into()),
                event_types: None,
                enabled: Some(true),
            },
        })
        .await
        .expect("webhooks_create");
    let wh_list = ctrl
        .webhooks_list(webhooks_list::Request {})
        .await
        .expect("webhooks_list");
    assert_eq!(wh_list.webhooks.len(), 1);

    let initiated = utila
        .transactions()
        .asset_transfer(
            VaultId::new("v1"),
            AssetTransfer {
                asset: "native.ethereum-mainnet".into(),
                source: "vaults/v1/wallets/w1".into(),
                destination: "0x000000000000000000000000000000000000dead".into(),
                amount: dec!(2),
                memo: None,
                sponsor: None,
                pay_fee_from_amount: None,
                stellar_memo: None,
                xrpl_destination_tag: None,
            },
        )
        .send()
        .await
        .expect("utilars initiate");
    let tx = initiated.transaction.expect("tx");
    assert_eq!(tx.state, Some(TransactionState::AwaitingApproval));
    let tx_id = tx.name.as_ref().expect("ref").transaction.clone();

    let tr = ctrl
        .transactions_control_transition(transactions_control_transition::Request {
            vault_id: "v1".into(),
            transaction_id: tx_id.as_str().into(),
            body: wire::TransitionTransactionRequest {
                state: wire::TransactionState::CONFIRMED,
                hash: None,
                block_number: None,
                error: None,
            },
        })
        .await
        .expect("transition to Confirmed");
    assert_eq!(tr.previous_state, wire::TransactionState::AWAITINGAPPROVAL);
    assert_eq!(tr.state, wire::TransactionState::CONFIRMED);
    assert!(tr.hash.is_some());

    let deliveries = ctrl
        .webhooks_list_deliveries(webhooks_list_deliveries::Request {
            vault_id: Some("v1".into()),
            event_type: Some("TRANSACTION_STATE_UPDATED".into()),
            resource: None,
            status: Some("delivered".into()),
        })
        .await
        .expect("list deliveries");
    let delivery_id = deliveries
        .deliveries
        .first()
        .expect("at least one delivered webhook")
        .id
        .clone();
    let replayed = ctrl
        .webhooks_replay_delivery(webhooks_replay_delivery::Request { id: delivery_id })
        .await
        .expect("replay delivery");
    assert_eq!(replayed.status, wire::WebhookDeliveryStatus::Delivered);

    let replay_missing = ctrl
        .webhooks_replay_delivery(webhooks_replay_delivery::Request {
            id: "does-not-exist".into(),
        })
        .await
        .expect_err("missing delivery should be Refused 404");
    assert!(matches!(
        replay_missing,
        ClientError::Refused(webhooks_replay_delivery::Refusal::Status404(_))
    ));

    ctrl.webhooks_remove(webhooks_remove::Request { id: wh.id })
        .await
        .expect("webhooks_remove");
    recv_task.abort();
}

#[tokio::test]
async fn cli_binary_exercised_via_generated_control_client_and_utilars() {
    let cli = SpawnedCli::spawn();
    let ctrl = Client::new(Reqwest::default(), &cli.base_url);

    let signer = SignerSource::local_pem(TEST_RSA_PEM.as_bytes()).expect("signer");
    let utila = UtilaClient::builder()
        .credential(TEST_SERVICE_ACCOUNT, signer)
        .base_url(&cli.base_url)
        .build()
        .expect("build UtilaClient");

    let w1_eth_addr = verify_cli_setup_and_seeding(&ctrl).await;
    verify_cli_config_balances_and_external(&ctrl, w1_eth_addr).await;
    verify_cli_webhooks_and_tx_transition(&ctrl, &utila).await;

    // 8. Faults CRUD + live HTTP 429 fault verification via UtilaClient
    let fault = ctrl
        .faults_create(faults_create::Request {
            body: wire::CreateFaultRequest {
                r#match: wire::FaultMatch {
                    method: Some(wire::HttpMethod::GET),
                    path_pattern: Some("/v2/vaults".into()),
                    vault_id: None,
                    wallet_id: None,
                    asset: None,
                    destination_address: None,
                    event_types: None,
                },
                action: wire::FaultAction::Http(wire::HttpFaultAction {
                    kind: "http".into(),
                    status: Some(429),
                    code: Some(8),
                    message: Some("cli fault 429".into()),
                    delay_ms: Some(0),
                }),
                remaining: Some(1),
            },
        })
        .await
        .expect("faults_create");
    let flist = ctrl
        .faults_list(faults_list::Request {})
        .await
        .expect("faults_list");
    assert_eq!(flist.faults.len(), 1);

    let err_429 = utila
        .vaults()
        .list()
        .send()
        .await
        .expect_err("fault should trigger 429");
    assert!(err_429.to_string().contains("cli fault 429"));
    let vaults_ok = utila
        .vaults()
        .list()
        .send()
        .await
        .expect("second call succeeds");
    assert_eq!(vaults_ok.vaults.len(), 1);

    ctrl.faults_remove(faults_remove::Request { id: fault.id })
        .await
        .expect("faults_remove");
    ctrl.faults_clear_all(faults_clear_all::Request {})
        .await
        .expect("faults_clear_all");

    // 9. Invalid `reseed` returns typed 400 Refused; valid `reseed=true` resets server
    let bad_reset = ctrl
        .lifecycle_reset(lifecycle_reset::Request {
            reseed: Some("bogus".into()),
        })
        .await
        .expect_err("invalid reseed must return 400");
    assert!(matches!(
        bad_reset,
        ClientError::Refused(lifecycle_reset::Refusal::Status400(_))
    ));

    let reset = ctrl
        .lifecycle_reset(lifecycle_reset::Request {
            reseed: Some("true".into()),
        })
        .await
        .expect("lifecycle_reset");
    assert!(reset.reset);
    assert!(reset.reseeded);
    let vaults_after_reset = utila.vaults().list().send().await.expect("empty vaults");
    assert!(vaults_after_reset.vaults.is_empty());
}
