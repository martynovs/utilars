//! Unit tests for `utila-mock` engine lifecycle and OCC ledger.

#![forbid(clippy::too_many_lines)]
#![allow(clippy::unwrap_used, reason = "unit tests assert with unwrap")]

use std::sync::Arc;

use chrono::Utc;
use rust_decimal::dec;
use utila_mock::auth::AuthConfig;
use utila_mock::config::{
    AmlAction, AmlRules, AssetAmount, Clock, ConfigPatch, FakeClock, PatchField, RuntimeConfig,
    TxMode, DEFAULT_JWT_AUDIENCE,
};
use utila_mock::db::{Store, VaultRow, WalletAddressRow, WalletRow};
use utila_mock::engine::ledger::*;
use utila_mock::engine::transactions::{ExternalTransferRequest, TransitionGuard, TxError};
use utila_mock::engine::Engine;
use utila_mock::webhooks::WebhookDispatcher;
use utilars::wire::{
    TransactionsInitiateTransactionBody, V2AssetTransfer, V2InitiateTransactionRequestDetails,
    V2TransactionStateEnum, V2VoteOnTransactionRequestRequestVote,
};

const TEST_KEY_PEM: &str = include_str!("../../utilars/tests/test_key.pem");

async fn test_engine(mode: TxMode) -> Engine {
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let webhooks = WebhookDispatcher::new(Some(TEST_KEY_PEM)).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Utc::now()));
    let cfg = RuntimeConfig {
        tx_mode: mode,
        ..RuntimeConfig::default()
    };
    let auth = AuthConfig {
        strict: false,
        public_key_pem: None,
        jwt_audience: DEFAULT_JWT_AUDIENCE.into(),
        jwt_subject: None,
    };
    let engine = Engine::builder(store, webhooks)
        .config(cfg)
        .clock(clock)
        .auth(auth)
        .build();
    let ts = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    engine
        .store
        .upsert_vault(&VaultRow {
            id: "v1".into(),
            display_name: "Vault 1".into(),
            created_at: ts,
        })
        .await
        .unwrap();
    engine
        .store
        .upsert_wallet(&WalletRow {
            vault_id: "v1".into(),
            id: "w1".into(),
            display_name: "Hot".into(),
            external: false,
            archived: false,
            networks: vec!["networks/ethereum-mainnet".into()],
            created_at: ts,
        })
        .await
        .unwrap();
    engine
        .store
        .upsert_address(&WalletAddressRow {
            vault_id: "v1".into(),
            wallet_id: "w1".into(),
            id: "a1".into(),
            network: "networks/ethereum-mainnet".into(),
            address: "0x1111111111111111111111111111111111111111".into(),
            display_name: "Primary".into(),
            created_at: ts,
        })
        .await
        .unwrap();
    let _ = mutate_wallet_balance(
        &engine.store,
        BalanceMutationMode::Set,
        "v1",
        "w1",
        "",
        "assets/native.ethereum-mainnet",
        "10",
        None,
    )
    .await
    .unwrap();
    engine
}

fn transfer_req(dest: &str, amount: &str) -> TransactionsInitiateTransactionBody {
    TransactionsInitiateTransactionBody {
        annotations: std::collections::HashMap::new(),
        designated_signers: vec![],
        details: V2InitiateTransactionRequestDetails {
            asset_transfer: Some(V2AssetTransfer {
                amount: amount.into(),
                asset: "assets/native.ethereum-mainnet".into(),
                destination: dest.into(),
                memo: None,
                pay_fee_from_amount: None,
                source: "vaults/v1/wallets/w1".into(),
                sponsor: None,
                stellar_options: None,
                xrpl_options: None,
            }),
            ..V2InitiateTransactionRequestDetails::default()
        },
        expire_time: None,
        external_id: Some("ord-1".into()),
        include_referenced_resources: None,
        note: None,
        priority: None,
        request_id: None,
        run_simulation: None,
        skip_initiator_approval: None,
        validate_only: None,
    }
}

#[tokio::test]
async fn auto_mode_confirms_and_idempotency_returns_same_tx() {
    let engine = test_engine(TxMode::Auto).await;
    let _ = engine
        .patch_config(&ConfigPatch {
            tx_delay_ms: Some(1),
            ..ConfigPatch::default()
        })
        .await
        .unwrap();

    let req = transfer_req("0xext", "2.5");
    let tx1 = engine
        .initiate_transaction("v1", Some("req-1"), &req, "alice")
        .await
        .unwrap();
    assert_eq!(tx1.state, "CONFIRMED");
    assert!(tx1.tx_hash.is_some());

    // Same requestId returns existing tx without double-debiting.
    let tx2 = engine
        .initiate_transaction("v1", Some("req-1"), &req, "alice")
        .await
        .unwrap();
    assert_eq!(tx1.id, tx2.id);

    let bal = engine
        .store
        .get_balance("v1", "w1", "", "native.ethereum-mainnet")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bal.amount, "7.5");
    let ext = engine
        .store
        .get_external_balance("0xext", "native.ethereum-mainnet")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ext.amount, "2.5");
}

#[tokio::test]
async fn manual_quorum_aml_policy_and_external_deposit() {
    let engine = test_engine(TxMode::Manual).await;
    let _ = engine
        .patch_config(&ConfigPatch {
            vault_id: Some("v1".into()),
            approval_quorum: Some(2),
            auto_decline_above: PatchField::Set(AssetAmount {
                asset: utila_mock::AssetId::ETH,
                amount: "5".into(),
                frozen: None,
            }),
            aml_rules: Some(AmlRules {
                blocked_addresses: vec!["0xdead".into()],
                action: AmlAction::Deny,
            }),
            ..ConfigPatch::default()
        })
        .await
        .unwrap();

    // AML blocked destination -> DECLINED_BY_AML_POLICY.
    let aml_tx = engine
        .initiate_transaction("v1", None, &transfer_req("0xdead", "1"), "alice")
        .await
        .unwrap();
    assert_eq!(aml_tx.state, "DECLINED_BY_AML_POLICY");

    // Policy threshold exceeded -> DECLINED.
    let big_tx = engine
        .initiate_transaction("v1", None, &transfer_req("0xok", "6"), "alice")
        .await
        .unwrap();
    assert_eq!(big_tx.state, "DECLINED");

    // Quorum = 2 -> stays AWAITING_APPROVAL after 1 vote, becomes SIGNED after 2nd.
    let tx = engine
        .initiate_transaction("v1", None, &transfer_req("0xok", "1"), "alice")
        .await
        .unwrap();
    assert_eq!(tx.state, "AWAITING_APPROVAL");
    let after1 = engine
        .vote_transaction(
            "v1",
            &tx.id,
            "u1",
            V2VoteOnTransactionRequestRequestVote::Approve,
        )
        .await
        .unwrap();
    assert_eq!(after1.state, "AWAITING_APPROVAL");
    let after2 = engine
        .vote_transaction(
            "v1",
            &tx.id,
            "u2",
            V2VoteOnTransactionRequestRequestVote::Approve,
        )
        .await
        .unwrap();
    assert_eq!(after2.state, "SIGNED");

    // External deposit into w1 address creates INCOMING tx and credits balance.
    let dep = engine
        .external_transfer(&ExternalTransferRequest {
            from_address: "0xexternal".into(),
            to_address: "0x1111111111111111111111111111111111111111".into(),
            asset: utila_mock::AssetId::ETH,
            amount: "3".into(),
            tx_hash: None,
            memo: None,
            target_state: Some(V2TransactionStateEnum::Confirmed),
        })
        .await
        .unwrap();
    assert!(dep.transaction_name.is_some());
    assert_eq!(dep.state, V2TransactionStateEnum::Confirmed);
    let bal = engine
        .store
        .get_balance("v1", "w1", "", "native.ethereum-mainnet")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bal.amount, "13");
}

#[tokio::test]
async fn reserve_cancel_and_settle_external_withdrawal() {
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let _ = mutate_wallet_balance(
        &store,
        BalanceMutationMode::Set,
        "v1",
        "w1",
        "",
        "assets/native.ethereum-mainnet",
        "10.0",
        None,
    )
    .await
    .unwrap();

    // Insufficient balance rejected when checks enabled.
    {
        let mut db_tx = store.begin().await.unwrap();
        let err = reserve_balance_tx(
            &store,
            &mut db_tx,
            "v1",
            "w1",
            "",
            "native.ethereum-mainnet",
            dec!(11),
            false,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, LedgerError::InsufficientBalance { .. }));
    }

    // Reserve 4 ETH, then release on cancel inside SQL transactions.
    {
        let mut db_tx = store.begin().await.unwrap();
        reserve_balance_tx(
            &store,
            &mut db_tx,
            "v1",
            "w1",
            "",
            "native.ethereum-mainnet",
            dec!(4),
            false,
        )
        .await
        .unwrap();
        release_reservation_tx(
            &store,
            &mut db_tx,
            "v1",
            "w1",
            "",
            "native.ethereum-mainnet",
            dec!(4),
        )
        .await
        .unwrap();
        db_tx.commit().await.unwrap();
    }

    // Reserve 3 ETH and settle to external address.
    {
        let mut db_tx = store.begin().await.unwrap();
        reserve_balance_tx(
            &store,
            &mut db_tx,
            "v1",
            "w1",
            "",
            "native.ethereum-mainnet",
            dec!(3),
            false,
        )
        .await
        .unwrap();
        settle_outgoing_confirmed_tx(
            &store,
            &mut db_tx,
            "v1",
            "w1",
            "",
            "native.ethereum-mainnet",
            &[("0xext".into(), dec!(3))],
        )
        .await
        .unwrap();
        db_tx.commit().await.unwrap();
    }

    let src = store
        .get_balance("v1", "w1", "", "native.ethereum-mainnet")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(src.amount, "7");
    assert_eq!(src.reserved, "0");

    let ext = store
        .get_external_balance("0xext", "native.ethereum-mainnet")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ext.amount, "3");
}

#[tokio::test]
async fn credit_destination_and_debit_external_balance() {
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let _ = mutate_external_balance(
        &store,
        "0xext",
        "native.ethereum-mainnet",
        BalanceMutationMode::Set,
        "3",
        None,
    )
    .await
    .unwrap();
    {
        let mut db_tx = store.begin().await.unwrap();
        credit_destination_tx(
            &store,
            &mut db_tx,
            "native.ethereum-mainnet",
            "vaults/v1/wallets/w1",
            dec!(1),
        )
        .await
        .unwrap();
        db_tx.commit().await.unwrap();
    }
    let _ = mutate_external_balance(
        &store,
        "0xext",
        "native.ethereum-mainnet",
        BalanceMutationMode::Debit,
        "1",
        Some("0.5"),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn occ_retry_and_decimal_helpers() {
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let src = mutate_wallet_balance(
        &store,
        BalanceMutationMode::Set,
        "v1",
        "w1",
        "",
        "assets/native.ethereum-mainnet",
        "10.0",
        None,
    )
    .await
    .unwrap();
    let mut db_tx = store.begin().await.unwrap();
    assert!(!store
        .cas_balance_tx(&mut db_tx, &src, Some(0))
        .await
        .unwrap());
    let mut calls = 0_u32;
    let val = with_occ_retry(
        || {
            calls += 1;
            async move {
                if calls == 1 {
                    Err(LedgerError::Conflict)
                } else {
                    Ok(42_u32)
                }
            }
        },
        is_ledger_conflict,
    )
    .await
    .unwrap();
    assert_eq!(val, 42);
    assert_eq!(calls, 2);
    assert!(is_retryable_db_err(&anyhow::anyhow!("database is locked")));
    assert!(is_retryable_db_err(&anyhow::anyhow!("database is busy")));
    assert!(is_retryable_db_err(&anyhow::anyhow!(
        "could not serialize access"
    )));
    assert!(is_retryable_db_err(&anyhow::anyhow!("deadlock detected")));
    assert!(!is_retryable_db_err(&anyhow::anyhow!("other error")));
    assert!(is_ledger_conflict(&LedgerError::Storage(anyhow::anyhow!(
        "database is locked"
    ))));
    assert!(!is_ledger_conflict(&LedgerError::InvalidAmount("x".into())));

    // Negative and malformed decimals are rejected.
    let _ = parse_decimal("-1").unwrap_err();
    let _ = parse_decimal("abc").unwrap_err();
    assert_eq!(
        parse_wallet_or_addr_ref("vaults/v1/wallets/w1/addresses/a1"),
        Some(("v1", "w1", "a1"))
    );
}

#[tokio::test]
async fn transition_guard_awaiting_rejection_and_inbound_manual_pause() {
    let engine = test_engine(TxMode::Auto).await;
    let tx = engine
        .initiate_transaction("v1", Some("guard-1"), &transfer_req("0xext", "1"), "alice")
        .await
        .unwrap();
    let err = engine
        .transition_transaction_guarded(
            "v1",
            &tx.id,
            V2TransactionStateEnum::Signed,
            TransitionGuard::AwaitingApproval,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, TxError::FailedPrecondition(_)));

    let _ = engine
        .patch_config(&ConfigPatch {
            vault_id: Some("v1".into()),
            tx_mode: Some(TxMode::Manual),
            pause_at_state: Some(V2TransactionStateEnum::Mined),
            ..ConfigPatch::default()
        })
        .await
        .unwrap();
    let dep = engine
        .external_transfer(&ExternalTransferRequest {
            from_address: "0xexternal_sender".into(),
            to_address: "0x1111111111111111111111111111111111111111".into(),
            asset: utila_mock::AssetId::ETH,
            amount: "2".into(),
            tx_hash: None,
            memo: None,
            target_state: None,
        })
        .await
        .unwrap();
    assert_eq!(dep.state, V2TransactionStateEnum::Mined);
}

#[tokio::test]
async fn seed_full_surface_and_replace_funded_tx_with_note() {
    use utila_mock::api::control::{
        SeedExternalBalance, SeedRequest, SeedVault, SeedWallet, SeedWalletAddress,
    };
    use utila_mock::config::AssetAmount;
    use utila_mock::db::catalog::{AssetRecord, NetworkRecord};
    use utila_mock::webhooks::CreateWebhookRequest;
    use utila_mock::{AssetId, NetworkId, VaultId, WalletId};

    let engine = test_engine(TxMode::Manual).await;
    let seed = SeedRequest {
        networks: vec![NetworkRecord {
            id: NetworkId::from_static("custom-net"),
            display_name: "Custom Net".into(),
            family: "EVM".into(),
            testnet: true,
            caip2: None,
            batch_contract_address: None,
        }],
        assets: vec![AssetRecord {
            id: AssetId::from_static("native.custom-net"),
            display_name: "Custom Coin".into(),
            symbol: "CST".into(),
            network: "custom-net".into(),
            decimals: 18,
            contract_address: None,
        }],
        vaults: vec![SeedVault {
            id: Some(VaultId::new("v_seed")),
            display_name: "Seeded".into(),
            config: None,
            wallets: vec![SeedWallet {
                id: Some(WalletId::new("w_seed")),
                display_name: "Wallet".into(),
                networks: vec!["ethereum-mainnet".into()],
                external: false,
                archived: false,
                addresses: vec![SeedWalletAddress {
                    network: "ethereum-mainnet".into(),
                    address: Some("0x2222222222222222222222222222222222222222".into()),
                    display_name: Some("Primary".into()),
                }],
                balances: vec![AssetAmount {
                    asset: AssetId::ETH,
                    amount: "5".into(),
                    frozen: None,
                }],
            }],
        }],
        external_balances: vec![],
        webhooks: vec![CreateWebhookRequest {
            url: "http://127.0.0.1:1/seed-hook".into(),
            vault_id: Some(VaultId::new("v_seed")),
            event_types: None,
            enabled: true,
        }],
    };
    let seeded = engine.seed(&seed).await.unwrap();
    assert_eq!(seeded.webhook_ids.len(), 1);
    assert_eq!(
        seeded.vaults[0].wallets[0].addresses[0].address,
        "0x2222222222222222222222222222222222222222"
    );

    // Invalid external balance amount surfaces as an Engine::seed error.
    let bad_seed = SeedRequest {
        external_balances: vec![SeedExternalBalance {
            address: "0xbad".into(),
            balances: vec![AssetAmount {
                asset: AssetId::ETH,
                amount: "not-a-decimal".into(),
                frozen: None,
            }],
        }],
        ..SeedRequest::default()
    };
    let _ = engine.seed(&bad_seed).await.unwrap_err();

    // Replace a non-terminal wallet-funded transaction with an explicit note.
    let tx = engine
        .initiate_transaction("v1", Some("rep-1"), &transfer_req("0xext", "1.5"), "alice")
        .await
        .unwrap();
    let replaced = engine
        .replace_transaction("v1", &tx.id, Some("bump fee".into()))
        .await
        .unwrap();
    assert_eq!(replaced.note.as_deref(), Some("bump fee"));
    assert!(replaced.reserved);
    assert_eq!(replaced.state, "PUBLISHED");
}
