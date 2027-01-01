//! Comprehensive network-less (`TestServer::start_unix()`) test suite.
//!
//! Opens **zero TCP sockets** — every request from `utilars::UtilaClient` travels over a
//! per-test Unix domain socket, making the entire suite safe under `--network=none` sandboxes
//! and parallel test runners.

#![forbid(clippy::too_many_lines)]
#![cfg(unix)]

use rust_decimal::dec;
use utila_mock::api::control::{SeedExternalBalance, SeedRequest, SeedVault, SeedWallet};
use utila_mock::config::{
    AmlAction, AmlRules, AssetAmount, ConfigPatch, PatchField, RuntimeConfig, TxMode,
};
use utila_mock::engine::transactions::ExternalTransferRequest;
use utila_mock::faults::{CreateFaultRequest, FaultAction, FaultMatch};
use utila_mock::webhooks::WebhookDeliveryStatus;
use utila_mock::TestServer;
use utilars::webhook::{verify_with_key, Event, TransactionState, WebhookKey};
use utilars::wire::V2TransactionStateEnum;
use utilars::{AssetTransfer, NetworkId, VaultId, Vote, WalletId};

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

async fn verify_uds_http_and_tx_outcome_faults(
    server: &TestServer,
    client: &utilars::UtilaClient,
    v1: &VaultId,
) {
    let _ = server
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
                    message: Some("rate limited".into()),
                    delay_ms: 0,
                },
                remaining: Some(1),
            },
            &server.clock,
        )
        .await;
    let err_429 = client
        .vaults()
        .list()
        .send()
        .await
        .expect_err("first call hits 429");
    assert!(err_429.to_string().contains("rate limited"));
    let ok = client
        .vaults()
        .list()
        .send()
        .await
        .expect("second succeeds");
    assert_eq!(ok.vaults.len(), 1);

    let _ = server
        .faults
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch {
                    destination_address: Some("0x000000000000000000000000000000000000fa11".into()),
                    ..FaultMatch::default()
                },
                action: FaultAction::TxOutcome {
                    state: V2TransactionStateEnum::MinedFailed,
                    error: Some("out of gas".into()),
                },
                remaining: Some(1),
            },
            &server.clock,
        )
        .await;
    let failed = client
        .transactions()
        .asset_transfer(
            v1.clone(),
            AssetTransfer {
                asset: ETH_BARE,
                source: "vaults/v1/wallets/hot".into(),
                destination: "0x000000000000000000000000000000000000fa11".into(),
                amount: dec!(4),
                memo: None,
                sponsor: None,
                pay_fee_from_amount: None,
                stellar_memo: None,
                xrpl_destination_tag: None,
            },
        )
        .send()
        .await
        .expect("mined failed");
    assert_eq!(
        failed.transaction.as_ref().and_then(|t| t.state.clone()),
        Some(TransactionState::MinedFailed)
    );
    let bal_after_fail = server
        .store
        .get_balance("v1", "hot", "", &ETH_BARE)
        .await
        .expect("bal")
        .expect("exists");
    assert_eq!(bal_after_fail.amount, "25");
    assert_eq!(bal_after_fail.reserved, "0");
}

async fn verify_uds_tx_stall_fault(
    server: &TestServer,
    client: &utilars::UtilaClient,
    v1: &VaultId,
) -> utilars::TransactionId {
    let _ = server
        .faults
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch {
                    destination_address: Some("0x00000000000000000000000000000000000057a1".into()),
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
    let stalled = client
        .transactions()
        .asset_transfer(
            v1.clone(),
            AssetTransfer {
                asset: ETH_BARE,
                source: "vaults/v1/wallets/hot".into(),
                destination: "0x00000000000000000000000000000000000057a1".into(),
                amount: dec!(3),
                memo: None,
                sponsor: None,
                pay_fee_from_amount: None,
                stellar_memo: None,
                xrpl_destination_tag: None,
            },
        )
        .send()
        .await
        .expect("stalled");
    assert_eq!(
        stalled.transaction.as_ref().and_then(|t| t.state.clone()),
        Some(TransactionState::Published)
    );
    let stalled_id = stalled
        .transaction
        .as_ref()
        .and_then(|t| t.name.as_ref())
        .expect("ref")
        .transaction
        .clone();
    assert_eq!(
        server
            .store
            .get_balance("v1", "hot", "", &ETH_BARE)
            .await
            .expect("bal")
            .expect("exists")
            .reserved,
        "3"
    );
    server
        .transition_transaction(
            "v1",
            stalled_id.as_str(),
            V2TransactionStateEnum::Confirmed,
            None,
            None,
            None,
        )
        .await
        .expect("confirm stalled");
    let bal_after_confirm = server
        .store
        .get_balance("v1", "hot", "", &ETH_BARE)
        .await
        .expect("bal")
        .expect("exists");
    assert_eq!(bal_after_confirm.amount, "22");
    assert_eq!(bal_after_confirm.reserved, "0");
    stalled_id
}

async fn verify_uds_webhooks_and_idempotency(
    server: &TestServer,
    client: &utilars::UtilaClient,
    v1: &VaultId,
    key: &WebhookKey,
) {
    let _ = server
        .faults
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch {
                    event_types: Some(vec!["WALLET_CREATED".into()]),
                    ..FaultMatch::default()
                },
                action: FaultAction::WebhookDrop,
                remaining: Some(1),
            },
            &server.clock,
        )
        .await;
    let _ = client
        .wallets()
        .create(v1.clone(), "Drop Hook Wallet")
        .network(NetworkId::new("ethereum-mainnet"))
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

    let _ = server
        .faults
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch {
                    event_types: Some(vec!["WALLET_CREATED".into()]),
                    ..FaultMatch::default()
                },
                action: FaultAction::WebhookBadSignature,
                remaining: Some(1),
            },
            &server.clock,
        )
        .await;
    let _ = client
        .wallets()
        .create(v1.clone(), "Bad Sig Wallet")
        .send()
        .await
        .expect("create wallet 2");
    let recorded = server.webhooks.list_deliveries(
        Some("v1"),
        Some("WALLET_CREATED"),
        None,
        Some(WebhookDeliveryStatus::Recorded),
    );
    let bad_rec = recorded.last().expect("recorded");
    let raw = serde_json::to_vec(&bad_rec.payload).expect("json");
    let _ = verify_with_key(&raw, &bad_rec.signature_header, key)
        .expect_err("bad signature must fail verification");

    let mk_req = || AssetTransfer {
        asset: ETH_BARE,
        source: "vaults/v1/wallets/hot".into(),
        destination: "0x000000000000000000000000000000000000beef".into(),
        amount: dec!(2),
        memo: None,
        sponsor: None,
        pay_fee_from_amount: None,
        stellar_memo: None,
        xrpl_destination_tag: None,
    };
    let (r1, r2) = tokio::join!(
        client
            .transactions()
            .asset_transfer(v1.clone(), mk_req())
            .request_id("uds-idem-1")
            .send(),
        client
            .transactions()
            .asset_transfer(v1.clone(), mk_req())
            .request_id("uds-idem-1")
            .send(),
    );
    assert_eq!(
        r1.expect("r1").transaction.map(|t| t.name),
        r2.expect("r2").transaction.map(|t| t.name)
    );
    assert_eq!(
        server
            .store
            .get_balance("v1", "hot", "", &ETH_BARE)
            .await
            .expect("bal")
            .expect("exists")
            .amount,
        "20"
    );
}

async fn verify_uds_aml_policy_and_quorum(
    server: &TestServer,
    client: &utilars::UtilaClient,
    v1: &VaultId,
) {
    let _ = server
        .patch_config(&ConfigPatch {
            vault_id: Some("v1".into()),
            tx_mode: Some(TxMode::Manual),
            approval_quorum: Some(1),
            auto_decline_above: PatchField::Set(AssetAmount {
                asset: ETH_BARE,
                amount: "10".into(),
                frozen: None,
            }),
            aml_rules: Some(AmlRules {
                blocked_addresses: vec!["0x000000000000000000000000000000000000baad".into()],
                action: AmlAction::Deny,
            }),
            ..ConfigPatch::default()
        })
        .await
        .expect("patch config");

    let aml_tx = client
        .transactions()
        .asset_transfer(
            v1.clone(),
            AssetTransfer {
                asset: ETH_BARE,
                source: "vaults/v1/wallets/hot".into(),
                destination: "0x000000000000000000000000000000000000baad".into(),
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
        .expect("aml tx");
    assert_eq!(
        aml_tx.transaction.as_ref().and_then(|t| t.state.clone()),
        Some(TransactionState::DeclinedByAmlPolicy)
    );

    let big_tx = client
        .transactions()
        .asset_transfer(
            v1.clone(),
            AssetTransfer {
                asset: ETH_BARE,
                source: "vaults/v1/wallets/hot".into(),
                destination: "0x000000000000000000000000000000000000cafe".into(),
                amount: dec!(15),
                memo: None,
                sponsor: None,
                pay_fee_from_amount: None,
                stellar_memo: None,
                xrpl_destination_tag: None,
            },
        )
        .send()
        .await
        .expect("policy decline");
    assert_eq!(
        big_tx.transaction.as_ref().and_then(|t| t.state.clone()),
        Some(TransactionState::Declined)
    );

    let ok_manual = client
        .transactions()
        .asset_transfer(
            v1.clone(),
            AssetTransfer {
                asset: ETH_BARE,
                source: "vaults/v1/wallets/hot".into(),
                destination: "0x000000000000000000000000000000000000cafe".into(),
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
        .expect("manual tx");
    let manual_id = ok_manual
        .transaction
        .as_ref()
        .and_then(|t| t.name.as_ref())
        .expect("ref")
        .transaction
        .clone();
    let voted = client
        .transactions()
        .vote(v1.clone(), manual_id.as_str(), Vote::Approve)
        .await
        .expect("vote");
    assert_eq!(voted.as_deref(), Some("SIGNED"));
}

#[tokio::test]
async fn faults_webhooks_quorum_aml_idempotency_and_reset_over_uds() {
    let server = TestServer::builder()
        .config(RuntimeConfig::default())
        .start_unix()
        .await
        .expect("start_unix");
    let seed = treasury_and_external_seed();
    server.set_startup_seed(seed.clone());
    let _ = server.seed(&seed).await.expect("seed");

    let client = server.client();
    let v1 = VaultId::new("v1");
    let key = WebhookKey::from_pem(server.webhooks.public_key_pem()).expect("key");

    verify_uds_http_and_tx_outcome_faults(&server, client, &v1).await;
    let stalled_id = verify_uds_tx_stall_fault(&server, client, &v1).await;
    verify_uds_webhooks_and_idempotency(&server, client, &v1, &key).await;
    verify_uds_aml_policy_and_quorum(&server, client, &v1).await;

    // Verify the signed webhook event for the confirmed `stalled_id` transfer.
    let stalled_resource = utila_mock::TransactionRef::resource_name(&v1, &stalled_id);
    let confirmed_hooks = server.webhooks.list_deliveries(
        Some("v1"),
        Some("TRANSACTION_STATE_UPDATED"),
        Some(&stalled_resource),
        Some(WebhookDeliveryStatus::Recorded),
    );
    let confirmed_hook = confirmed_hooks.last().expect("confirmed hook");
    let raw_hook = serde_json::to_vec(&confirmed_hook.payload).expect("json");
    let verified =
        verify_with_key(&raw_hook, &confirmed_hook.signature_header, &key).expect("verify");
    let event = Event::parse(verified).expect("parse event");
    assert!(
        matches!(
            event,
            Event::TransactionStateUpdated {
                new_state: TransactionState::Confirmed,
                ..
            }
        ),
        "expected Confirmed event, got {event:?}"
    );

    // 7. reset(true) restores startup seed, clears faults & webhook deliveries, and restores Auto mode
    server.reset(true).await.expect("reset");
    assert_eq!(server.faults.list().len(), 0);
    assert_eq!(
        server
            .webhooks
            .list_deliveries(None, None, None, None)
            .len(),
        0
    );
    assert_eq!(
        server.effective_config("v1").await.expect("cfg").tx_mode,
        TxMode::Auto
    );
    assert_eq!(
        server
            .store
            .get_balance("v1", "hot", "", &ETH_BARE)
            .await
            .expect("bal")
            .expect("exists")
            .amount,
        "25"
    );
    assert_eq!(
        server
            .store
            .get_external_balance("0xabcd000000000000000000000000000000000001", &ETH_BARE)
            .await
            .expect("ext")
            .expect("exists")
            .amount,
        "40"
    );
}

fn assert_confirmed_tx_webhook(server: &TestServer, resource: &str, wh_key: &WebhookKey) {
    let hooks = server.webhooks.list_deliveries(
        Some("v1"),
        Some("TRANSACTION_STATE_UPDATED"),
        Some(resource),
        Some(WebhookDeliveryStatus::Recorded),
    );
    let hook = hooks.last().expect("confirmed hook");
    let raw = serde_json::to_vec(&hook.payload).expect("json");
    let verified = verify_with_key(&raw, &hook.signature_header, wh_key).expect("sig");
    assert!(matches!(
        Event::parse(verified).expect("event"),
        Event::TransactionStateUpdated {
            new_state: TransactionState::Confirmed,
            ..
        }
    ));
}

async fn run_deposit_phase(
    server: &TestServer,
    v1: &VaultId,
    deposit_w: &WalletId,
    customer_addr: &str,
    deposit_addr: String,
    wh_key: &WebhookKey,
) {
    let client = server.client();
    let deposit = server
        .external_transfer(&ExternalTransferRequest {
            from_address: customer_addr.into(),
            to_address: deposit_addr,
            asset: ETH_BARE,
            amount: "10".into(),
            tx_hash: None,
            memo: Some("user-1 deposit".into()),
            target_state: None,
        })
        .await
        .expect("deposit");
    assert_eq!(deposit.state, V2TransactionStateEnum::Confirmed);
    assert_confirmed_tx_webhook(server, &deposit.transaction_name.expect("tx name"), wh_key);

    let dep_bals = client
        .balances()
        .query_wallet_balances(v1.clone(), deposit_w.clone())
        .send()
        .await
        .expect("query deposit balance");
    assert_eq!(dep_bals.balances.len(), 1);
    assert_eq!(
        dep_bals.balances.first().expect("bal").amount.value(),
        10_000_000_000_000_000_000_u128
    );
    assert_eq!(
        server
            .store
            .get_external_balance(customer_addr, &ETH_BARE)
            .await
            .expect("customer after deposit")
            .expect("exists")
            .amount,
        "15"
    );
}

async fn run_sweep_phase(
    server: &TestServer,
    v1: &VaultId,
    deposit_w: &WalletId,
    treasury_w: &WalletId,
    wh_key: &WebhookKey,
) {
    let client = server.client();
    let sweep_req = || AssetTransfer {
        asset: ETH_BARE,
        source: "vaults/v1/wallets/deposit-u1".into(),
        destination: "vaults/v1/wallets/treasury".into(),
        amount: dec!(10),
        memo: Some("sweep u1 -> treasury".into()),
        sponsor: None,
        pay_fee_from_amount: None,
        stellar_memo: None,
        xrpl_destination_tag: None,
    };
    let sweep = client
        .transactions()
        .asset_transfer(v1.clone(), sweep_req())
        .request_id("sweep-u1-001")
        .send()
        .await
        .expect("sweep");
    let sweep_tx = sweep.transaction.expect("sweep tx");
    assert_eq!(sweep_tx.state, Some(TransactionState::Confirmed));
    let sweep_id = sweep_tx
        .name
        .as_ref()
        .expect("sweep ref")
        .transaction
        .clone();

    let sweep_replay = client
        .transactions()
        .asset_transfer(v1.clone(), sweep_req())
        .request_id("sweep-u1-001")
        .send()
        .await
        .expect("idempotent sweep replay");
    assert_eq!(
        sweep_replay.transaction.map(|t| t.name),
        Some(sweep_tx.name)
    );
    assert_confirmed_tx_webhook(
        server,
        &utila_mock::TransactionRef::resource_name(v1, &sweep_id),
        wh_key,
    );

    let dep_after_sweep = client
        .balances()
        .query_wallet_balances(v1.clone(), deposit_w.clone())
        .send()
        .await
        .expect("deposit after sweep");
    assert_eq!(
        server
            .store
            .get_balance("v1", "deposit-u1", "", &ETH_BARE)
            .await
            .expect("deposit store bal")
            .expect("exists")
            .reserved,
        "0"
    );
    assert_eq!(
        dep_after_sweep
            .balances
            .first()
            .expect("bal")
            .amount
            .value(),
        0_u128
    );
    let treasury_after_sweep = client
        .balances()
        .query_wallet_balances(v1.clone(), treasury_w.clone())
        .send()
        .await
        .expect("treasury after sweep");
    assert_eq!(
        treasury_after_sweep
            .balances
            .first()
            .expect("bal")
            .amount
            .value(),
        10_000_000_000_000_000_000_u128
    );
}

async fn run_payout_phase(
    server: &TestServer,
    v1: &VaultId,
    recipient_addr: &str,
    wh_key: &WebhookKey,
) {
    let client = server.client();
    let _ = server
        .patch_config(&ConfigPatch {
            vault_id: Some("v1".into()),
            tx_mode: Some(TxMode::Manual),
            approval_quorum: Some(1),
            ..ConfigPatch::default()
        })
        .await
        .expect("manual mode for payout");

    let payout = client
        .transactions()
        .asset_transfer(
            v1.clone(),
            AssetTransfer {
                asset: ETH_BARE,
                source: "vaults/v1/wallets/treasury".into(),
                destination: recipient_addr.into(),
                amount: dec!(6.5),
                memo: Some("payout #001".into()),
                sponsor: None,
                pay_fee_from_amount: None,
                stellar_memo: None,
                xrpl_destination_tag: None,
            },
        )
        .request_id("payout-001")
        .send()
        .await
        .expect("initiate payout");
    let payout_tx = payout.transaction.expect("payout tx");
    assert_eq!(payout_tx.state, Some(TransactionState::AwaitingApproval));
    let payout_id = payout_tx
        .name
        .as_ref()
        .expect("payout ref")
        .transaction
        .clone();

    let treasury_pending = server
        .store
        .get_balance("v1", "treasury", "", &ETH_BARE)
        .await
        .expect("bal")
        .expect("exists");
    assert_eq!(treasury_pending.amount, "10");
    assert_eq!(treasury_pending.reserved, "6.5");

    let overspend_err = client
        .transactions()
        .asset_transfer(
            v1.clone(),
            AssetTransfer {
                asset: ETH_BARE,
                source: "vaults/v1/wallets/treasury".into(),
                destination: recipient_addr.into(),
                amount: dec!(4),
                memo: None,
                sponsor: None,
                pay_fee_from_amount: None,
                stellar_memo: None,
                xrpl_destination_tag: None,
            },
        )
        .send()
        .await
        .expect_err("over-spend while 6.5 ETH reserved must fail");
    assert!(overspend_err
        .to_string()
        .contains("insufficient available balance"));

    let vote_state = client
        .transactions()
        .vote(v1.clone(), payout_id.as_str(), Vote::Approve)
        .await
        .expect("approve payout");
    assert_eq!(vote_state.as_deref(), Some("SIGNED"));
    let published = client
        .transactions()
        .publish(v1.clone(), payout_id.clone())
        .await
        .expect("publish payout");
    assert_eq!(published.state, Some(TransactionState::Published));
    server
        .transition_transaction(
            "v1",
            payout_id.as_str(),
            V2TransactionStateEnum::Confirmed,
            None,
            None,
            None,
        )
        .await
        .expect("confirm payout");
    assert_confirmed_tx_webhook(
        server,
        &utila_mock::TransactionRef::resource_name(v1, &payout_id),
        wh_key,
    );
}

fn exchange_vault_seed(customer_addr: &str) -> SeedRequest {
    SeedRequest {
        vaults: vec![SeedVault {
            id: Some("v1".into()),
            display_name: "Exchange Vault".into(),
            wallets: vec![
                SeedWallet {
                    id: Some("deposit-u1".into()),
                    display_name: "User 1 Deposit".into(),
                    external: false,
                    archived: false,
                    networks: vec!["networks/ethereum-mainnet".into()],
                    addresses: vec![],
                    balances: vec![],
                },
                SeedWallet {
                    id: Some("treasury".into()),
                    display_name: "Omnibus Treasury".into(),
                    external: false,
                    archived: false,
                    networks: vec!["networks/ethereum-mainnet".into()],
                    addresses: vec![],
                    balances: vec![],
                },
            ],
            config: None,
        }],
        external_balances: vec![SeedExternalBalance {
            address: customer_addr.into(),
            balances: vec![AssetAmount {
                asset: ETH_BARE,
                amount: "25".into(),
                frozen: None,
            }],
        }],
        ..SeedRequest::default()
    }
}

#[tokio::test]
async fn deposit_sweep_to_treasury_and_payout_over_uds() {
    let server = TestServer::start_unix().await.expect("start_unix");
    let customer_addr = "0x000000000000000000000000000000000000c057";
    let recipient_addr = "0x0000000000000000000000000000000000000ec1";

    let seeded = server
        .seed(&exchange_vault_seed(customer_addr))
        .await
        .expect("seed");

    let deposit_addr = seeded
        .vaults
        .first()
        .and_then(|v| v.wallets.first())
        .and_then(|w| w.addresses.first())
        .expect("deposit addr")
        .address
        .clone();

    let client = server.client();
    let v1 = VaultId::new("v1");
    let deposit_w = WalletId::new("deposit-u1");
    let treasury_w = WalletId::new("treasury");
    let wh_key = WebhookKey::from_pem(server.webhooks.public_key_pem()).expect("webhook key");

    run_deposit_phase(
        &server,
        &v1,
        &deposit_w,
        customer_addr,
        deposit_addr,
        &wh_key,
    )
    .await;
    run_sweep_phase(&server, &v1, &deposit_w, &treasury_w, &wh_key).await;
    run_payout_phase(&server, &v1, recipient_addr, &wh_key).await;

    // Final balances across all 4 actors (exact conservation: 15 + 0 + 3.5 + 6.5 == 25 ETH).
    let deposit_final = client
        .balances()
        .query_wallet_balances(v1.clone(), deposit_w)
        .send()
        .await
        .expect("deposit final");
    assert_eq!(
        deposit_final.balances.first().expect("bal").amount.value(),
        0_u128
    );
    let treasury_final = client
        .balances()
        .query_wallet_balances(v1, treasury_w)
        .send()
        .await
        .expect("treasury final");
    assert_eq!(
        treasury_final.balances.first().expect("bal").amount.value(),
        3_500_000_000_000_000_000_u128
    );
    assert_eq!(
        server
            .store
            .get_balance("v1", "treasury", "", &ETH_BARE)
            .await
            .expect("bal")
            .expect("exists")
            .reserved,
        "0"
    );
    assert_eq!(
        server
            .store
            .get_external_balance(customer_addr, &ETH_BARE)
            .await
            .expect("customer")
            .expect("exists")
            .amount,
        "15"
    );
    assert_eq!(
        server
            .store
            .get_external_balance(recipient_addr, &ETH_BARE)
            .await
            .expect("recipient")
            .expect("exists")
            .amount,
        "6.5"
    );
}
