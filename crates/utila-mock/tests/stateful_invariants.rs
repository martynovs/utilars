//! Stateful property-based invariant tests (`proptest`) directly against `Engine` + SQLite.
//!
//! Verifies ledger conservation of funds, exact in-flight reservation accounting, absorbing
//! terminal states under v2 actions, idempotency, note isolation, and concurrent OCC races.

#![forbid(clippy::too_many_lines)]

use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use proptest::prelude::*;
use rust_decimal::Decimal;
use utila_mock::auth::AuthConfig;
use utila_mock::config::{Clock, FakeClock, RuntimeConfig, TxMode, DEFAULT_JWT_AUDIENCE};
use utila_mock::db::{Store, VaultRow, WalletAddressRow, WalletRow};
use utila_mock::engine::ledger::{
    mutate_external_balance, mutate_wallet_balance, parse_decimal, BalanceMutationMode, LedgerError,
};
use utila_mock::engine::transactions::{
    is_terminal_state, ExternalTransferRequest, TransitionGuard, TxError,
};
use utila_mock::engine::Engine;
use utila_mock::webhooks::WebhookDispatcher;
use utilars::wire::{
    TransactionsInitiateTransactionBody, V2AssetTransfer, V2InitiateTransactionRequestDetails,
    V2TransactionStateEnum, V2VoteOnTransactionRequestRequestVote,
};

const TEST_KEY_PEM: &str = include_str!("../../utilars/tests/test_key.pem");
const ASSET: &str = "native.ethereum-mainnet";
const ASSET_REF: &str = "assets/native.ethereum-mainnet";
const WALLETS: [&str; 2] = ["w1", "w2"];
const EXT_ADDRS: [&str; 2] = [
    "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
];
const FAIL_STATES: [V2TransactionStateEnum; 7] = [
    V2TransactionStateEnum::Failed,
    V2TransactionStateEnum::MinedFailed,
    V2TransactionStateEnum::Dropped,
    V2TransactionStateEnum::Expired,
    V2TransactionStateEnum::Declined,
    V2TransactionStateEnum::DeclinedByAmlPolicy,
    V2TransactionStateEnum::Canceled,
];

fn pick<T>(items: &[T], idx: usize) -> &T {
    items.get(idx % items.len()).expect("non-empty slice")
}

#[derive(Debug, Clone, Copy)]
enum Dest {
    Wallet(usize),
    External(usize),
}

impl Dest {
    fn to_dest_str(self) -> String {
        match self {
            Self::Wallet(i) => utila_mock::WalletRef::resource_name(
                &utila_mock::VaultId::from_static("v1"),
                &utila_mock::WalletId::new(*pick(&WALLETS, i)),
            ),
            Self::External(i) => (*pick(&EXT_ADDRS, i)).to_string(),
        }
    }
}

#[derive(Debug, Clone)]
enum Op {
    Initiate {
        src_wallet: usize,
        dest: Dest,
        amount: u32,
        req_slot: Option<u8>,
    },
    Vote {
        tx_idx: usize,
        voter: u8,
        approve: bool,
    },
    Cancel {
        tx_idx: usize,
    },
    Publish {
        tx_idx: usize,
    },
    ForceConfirm {
        tx_idx: usize,
    },
    ForceFail {
        tx_idx: usize,
        variant: u8,
    },
    ExternalTransfer {
        from_ext: usize,
        to_wallet: bool,
        to_idx: usize,
        amount: u32,
        confirm: bool,
    },
    SetNote {
        tx_idx: usize,
    },
    ConcurrentIdempotentInitiate {
        src_wallet: usize,
        dest: Dest,
        amount: u32,
        req_slot: u8,
    },
    ConcurrentCancelAndConfirm {
        tx_idx: usize,
    },
}

fn arb_dest() -> impl Strategy<Value = Dest> {
    prop_oneof![
        (0usize..2).prop_map(Dest::Wallet),
        (0usize..2).prop_map(Dest::External),
    ]
}

fn arb_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => (0usize..2, arb_dest(), 1u32..=35, prop::option::of(0u8..4)).prop_map(
            |(src_wallet, dest, amount, req_slot)| Op::Initiate {
                src_wallet,
                dest,
                amount,
                req_slot,
            },
        ),
        3 => (0usize..8, 0u8..3, any::<bool>()).prop_map(|(tx_idx, voter, approve)| Op::Vote {
            tx_idx,
            voter,
            approve,
        }),
        2 => (0usize..8).prop_map(|tx_idx| Op::Cancel { tx_idx }),
        2 => (0usize..8).prop_map(|tx_idx| Op::Publish { tx_idx }),
        3 => (0usize..8).prop_map(|tx_idx| Op::ForceConfirm { tx_idx }),
        2 => (0usize..8, 0u8..7).prop_map(|(tx_idx, variant)| Op::ForceFail { tx_idx, variant }),
        2 => (0usize..2, any::<bool>(), 0usize..2, 1u32..=20, any::<bool>()).prop_map(
            |(from_ext, to_wallet, to_idx, amount, confirm)| Op::ExternalTransfer {
                from_ext,
                to_wallet,
                to_idx,
                amount,
                confirm,
            },
        ),
        1 => (0usize..8).prop_map(|tx_idx| Op::SetNote { tx_idx }),
        2 => (0usize..2, arb_dest(), 1u32..=25, 0u8..4).prop_map(
            |(src_wallet, dest, amount, req_slot)| Op::ConcurrentIdempotentInitiate {
                src_wallet,
                dest,
                amount,
                req_slot,
            },
        ),
        2 => (0usize..8).prop_map(|tx_idx| Op::ConcurrentCancelAndConfirm { tx_idx }),
    ]
}

fn transfer_body(src_wallet: &str, dest: &str, amount: u32) -> TransactionsInitiateTransactionBody {
    TransactionsInitiateTransactionBody {
        annotations: HashMap::new(),
        designated_signers: vec![],
        details: V2InitiateTransactionRequestDetails {
            asset_transfer: Some(V2AssetTransfer {
                amount: amount.to_string(),
                asset: ASSET_REF.into(),
                destination: dest.into(),
                memo: None,
                pay_fee_from_amount: None,
                source: utila_mock::WalletRef::resource_name(
                    &utila_mock::VaultId::from_static("v1"),
                    &utila_mock::WalletId::new(src_wallet),
                ),
                sponsor: None,
                stellar_options: None,
                xrpl_options: None,
            }),
            ..V2InitiateTransactionRequestDetails::default()
        },
        expire_time: None,
        external_id: None,
        include_referenced_resources: None,
        note: None,
        priority: None,
        request_id: None,
        run_simulation: None,
        skip_initiator_approval: None,
        validate_only: None,
    }
}

async fn seed_initial_balances(engine: &Engine) {
    // Initial supply: w1 = 100, w2 = 50, ext0 = 50, ext1 = 0 => total = 200
    for (wid, amt) in [("w1", "100"), ("w2", "50")] {
        let _ = mutate_wallet_balance(
            &engine.store,
            BalanceMutationMode::Set,
            "v1",
            wid,
            "",
            ASSET_REF,
            amt,
            None,
        )
        .await
        .expect("wallet bal");
    }
    for (ext, amt) in [(EXT_ADDRS[0], "50"), (EXT_ADDRS[1], "0")] {
        let _ = mutate_external_balance(
            &engine.store,
            ext,
            ASSET_REF,
            BalanceMutationMode::Set,
            amt,
            None,
        )
        .await
        .expect("ext bal");
    }
}

async fn setup_engine() -> (Engine, [String; 2]) {
    let store = Store::connect("sqlite::memory:").await.expect("store");
    let webhooks = WebhookDispatcher::new(Some(TEST_KEY_PEM)).expect("webhooks");
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Utc::now()));
    let cfg = RuntimeConfig {
        tx_mode: TxMode::Manual,
        approval_quorum: 2,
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
        .expect("ts")
        .with_timezone(&Utc);
    engine
        .store
        .upsert_vault(&VaultRow {
            id: "v1".into(),
            display_name: "Prop Vault".into(),
            created_at: ts,
        })
        .await
        .expect("vault");

    let wallet_addrs = [
        "0x1111111111111111111111111111111111111111".to_string(),
        "0x2222222222222222222222222222222222222222".to_string(),
    ];
    for (idx, wid) in WALLETS.iter().enumerate() {
        engine
            .store
            .upsert_wallet(&WalletRow {
                vault_id: "v1".into(),
                id: (*wid).into(),
                display_name: format!("Wallet {wid}"),
                external: false,
                archived: false,
                networks: vec!["networks/ethereum-mainnet".into()],
                created_at: ts,
            })
            .await
            .expect("wallet");
        engine
            .store
            .upsert_address(&WalletAddressRow {
                vault_id: "v1".into(),
                wallet_id: (*wid).into(),
                id: "addr-0".into(),
                network: "networks/ethereum-mainnet".into(),
                address: pick(&wallet_addrs, idx).clone(),
                display_name: String::new(),
                created_at: ts,
            })
            .await
            .expect("addr");
    }

    seed_initial_balances(&engine).await;
    (engine, wallet_addrs)
}

async fn check_invariants(
    engine: &Engine,
    expected_total_supply: Decimal,
    tx_ids: &[String],
    tx_amounts: &HashMap<String, (String, Decimal)>,
) {
    // I1 & I2: Exact conservation of funds & 0 <= reserved <= amount.
    let mut total = Decimal::ZERO;
    let mut actual_reserved: HashMap<&str, Decimal> = HashMap::new();
    for wid in WALLETS {
        let bal = engine
            .store
            .get_balance("v1", wid, "", ASSET)
            .await
            .expect("get bal")
            .expect("wallet balance exists");
        let amt = parse_decimal(&bal.amount).expect("amt");
        let res = parse_decimal(&bal.reserved).expect("res");
        assert!(amt >= Decimal::ZERO, "negative amount on {wid}: {amt}");
        assert!(res >= Decimal::ZERO, "negative reserved on {wid}: {res}");
        assert!(
            res <= amt,
            "reserved ({res}) exceeded amount ({amt}) on {wid}"
        );
        total += amt;
        actual_reserved.insert(wid, res);
    }
    for ext in EXT_ADDRS {
        let bal = engine
            .store
            .get_external_balance(ext, ASSET)
            .await
            .expect("get ext bal")
            .expect("ext balance exists");
        let amt = parse_decimal(&bal.amount).expect("ext amt");
        assert!(amt >= Decimal::ZERO, "negative external amount on {ext}");
        total += amt;
    }

    let mut expected_reserved: HashMap<&str, Decimal> =
        WALLETS.iter().map(|&w| (w, Decimal::ZERO)).collect();

    for tid in tx_ids {
        let row = engine
            .store
            .get_transaction("v1", tid)
            .await
            .expect("get tx")
            .expect("tx exists");
        if row.direction == "OUTGOING" && !is_terminal_state(&row.state) {
            if let Some((src_w, amt)) = tx_amounts.get(tid) {
                if let Some(slot) = expected_reserved.get_mut(src_w.as_str()) {
                    *slot += *amt;
                }
            }
        }
    }

    assert_eq!(
        total, expected_total_supply,
        "conservation of funds violated: on-ledger {total} != expected {expected_total_supply}"
    );

    // I3: Exact reservation accounting for every wallet.
    for wid in WALLETS {
        assert_eq!(
            actual_reserved.get(wid),
            expected_reserved.get(wid),
            "reservation drift on {wid}: actual {:?} != expected {:?}",
            actual_reserved.get(wid),
            expected_reserved.get(wid)
        );
    }
}

struct RunState {
    expected_supply: Decimal,
    tx_ids: Vec<String>,
    tx_amounts: HashMap<String, (String, Decimal)>,
    seen_req_ids: HashMap<String, String>,
}

async fn incoming_mint_delta(
    engine: &Engine,
    before: &utila_mock::db::TransactionRow,
    tx_amounts: &HashMap<String, (String, Decimal)>,
    tid: &str,
) -> Decimal {
    if before.direction != "INCOMING" || is_terminal_state(&before.state) {
        return Decimal::ZERO;
    }
    let Some(from_addr) = &before.from_address else {
        return Decimal::ZERO;
    };
    let Some((_, amt)) = tx_amounts.get(tid) else {
        return Decimal::ZERO;
    };
    let sender_bal = engine
        .store
        .get_external_balance(from_addr, ASSET)
        .await
        .expect("ext bal")
        .map_or(Decimal::ZERO, |b| {
            parse_decimal(&b.amount).unwrap_or(Decimal::ZERO)
        });
    *amt - sender_bal.min(*amt)
}

async fn step_initiate(
    engine: &Engine,
    state: &mut RunState,
    src_wallet: usize,
    dest: Dest,
    amount: u32,
    req_slot: Option<u8>,
) {
    let wid = *pick(&WALLETS, src_wallet);
    let req = transfer_body(wid, &dest.to_dest_str(), amount);
    let rid = req_slot.map(|s| format!("req-{s}"));
    match engine
        .initiate_transaction("v1", rid.as_deref(), &req, "alice")
        .await
    {
        Ok(row) => {
            let id = row.id.to_string();
            if let Some(r) = rid {
                if let Some(prev_id) = state.seen_req_ids.get(&r) {
                    assert_eq!(prev_id, &id, "idempotency violated for {r}");
                } else {
                    state.seen_req_ids.insert(r, id.clone());
                }
            }
            state.tx_amounts.entry(id.clone()).or_insert_with(|| {
                state.tx_ids.push(id);
                (wid.into(), Decimal::from(amount))
            });
        }
        Err(e) => {
            assert!(
                matches!(e, TxError::Ledger(LedgerError::InsufficientBalance { .. })),
                "unexpected initiate error: {e:?}"
            );
        }
    }
}

async fn step_vote(engine: &Engine, tx_ids: &[String], tx_idx: usize, voter: u8, approve: bool) {
    if tx_ids.is_empty() {
        return;
    }
    let tid = pick(tx_ids, tx_idx);
    let before = engine
        .store
        .get_transaction("v1", tid)
        .await
        .expect("get")
        .expect("exists");
    let vote = if approve {
        V2VoteOnTransactionRequestRequestVote::Approve
    } else {
        V2VoteOnTransactionRequestRequestVote::Deny
    };
    let res = engine
        .vote_transaction("v1", tid, &format!("voter-{voter}"), vote)
        .await;
    if is_terminal_state(&before.state) || before.state != "AWAITING_APPROVAL" {
        assert!(
            matches!(res, Err(TxError::FailedPrecondition(_))),
            "vote on state {} should fail precondition, got {res:?}",
            before.state
        );
    } else {
        let _ = res.expect("vote on AWAITING_APPROVAL should succeed");
    }
}

async fn step_guarded_transition(
    engine: &Engine,
    tx_ids: &[String],
    tx_idx: usize,
    target: V2TransactionStateEnum,
    err_msg: Option<String>,
) {
    if tx_ids.is_empty() {
        return;
    }
    let tid = pick(tx_ids, tx_idx);
    let before = engine
        .store
        .get_transaction("v1", tid)
        .await
        .expect("get")
        .expect("exists");
    let res = engine
        .transition_transaction_guarded(
            "v1",
            tid,
            target,
            TransitionGuard::NonTerminal,
            None,
            None,
            err_msg,
        )
        .await;
    if is_terminal_state(&before.state) {
        assert!(matches!(res, Err(TxError::FailedPrecondition(_))));
    } else {
        let _ = res.expect("transition non-terminal");
    }
}

async fn step_force_confirm(engine: &Engine, state: &mut RunState, tx_idx: usize) {
    if state.tx_ids.is_empty() {
        return;
    }
    let tid = pick(&state.tx_ids, tx_idx);
    let before = engine
        .store
        .get_transaction("v1", tid)
        .await
        .expect("get")
        .expect("exists");
    let mint_delta = incoming_mint_delta(engine, &before, &state.tx_amounts, tid).await;
    let _ = engine
        .transition_transaction(
            "v1",
            tid,
            V2TransactionStateEnum::Confirmed,
            None,
            None,
            None,
        )
        .await
        .expect("force confirm");
    state.expected_supply += mint_delta;
}

#[expect(
    clippy::too_many_arguments,
    reason = "proptest Op::ExternalTransfer fields"
)]
async fn step_external_transfer(
    engine: &Engine,
    wallet_addrs: &[String; 2],
    state: &mut RunState,
    from_ext: usize,
    to_wallet: bool,
    to_idx: usize,
    amount: u32,
    confirm: bool,
) {
    let sender = *pick(&EXT_ADDRS, from_ext);
    let sender_bal = engine
        .store
        .get_external_balance(sender, ASSET)
        .await
        .expect("ext bal")
        .map_or(Decimal::ZERO, |b| {
            parse_decimal(&b.amount).unwrap_or(Decimal::ZERO)
        });
    let amt_dec = Decimal::from(amount);
    let minted_delta = if confirm {
        amt_dec - sender_bal.min(amt_dec)
    } else {
        Decimal::ZERO
    };
    let to_addr = if to_wallet {
        pick(wallet_addrs, to_idx).clone()
    } else {
        (*pick(&EXT_ADDRS, to_idx)).to_string()
    };
    let target_state = if confirm {
        V2TransactionStateEnum::Confirmed
    } else {
        V2TransactionStateEnum::Published
    };
    let resp = engine
        .external_transfer(&ExternalTransferRequest {
            from_address: sender.into(),
            to_address: to_addr,
            asset: ASSET_REF.into(),
            amount: amount.to_string(),
            tx_hash: None,
            memo: None,
            target_state: Some(target_state),
        })
        .await
        .expect("external transfer");
    state.expected_supply += minted_delta;
    if let Some(tx_name) = resp.transaction_name {
        let tid = tx_name.rsplit('/').next().expect("tid").to_string();
        state.tx_ids.push(tid.clone());
        state.tx_amounts.insert(tid, ("INCOMING".into(), amt_dec));
    }
}

async fn step_set_note(engine: &Engine, tx_ids: &[String], tx_idx: usize) {
    if tx_ids.is_empty() {
        return;
    }
    let tid = pick(tx_ids, tx_idx);
    let before = engine
        .store
        .get_transaction("v1", tid)
        .await
        .expect("get")
        .expect("exists");
    let note_ts = chrono::DateTime::parse_from_rfc3339("2026-01-02T00:00:00Z")
        .expect("note ts")
        .with_timezone(&Utc);
    assert!(engine
        .store
        .update_transaction_note("v1", tid, Some("prop-note"), note_ts)
        .await
        .expect("set note"));
    let after = engine
        .store
        .get_transaction("v1", tid)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(before.state, after.state);
    assert_eq!(before.reserved, after.reserved);
    assert_eq!(before.settled, after.settled);
    assert_eq!(before.destinations, after.destinations);
}

async fn step_concurrent_idempotent_initiate(
    engine: &Engine,
    state: &mut RunState,
    src_wallet: usize,
    dest: Dest,
    amount: u32,
    req_slot: u8,
) {
    let wid = *pick(&WALLETS, src_wallet);
    let req = transfer_body(wid, &dest.to_dest_str(), amount);
    let rid = format!("conc-req-{req_slot}");
    let (r1, r2) = tokio::join!(
        engine.initiate_transaction("v1", Some(&rid), &req, "alice"),
        engine.initiate_transaction("v1", Some(&rid), &req, "bob"),
    );
    assert_eq!(
        r1.is_ok(),
        r2.is_ok(),
        "concurrent idempotent initiate diverged for {rid}: r1={r1:?}, r2={r2:?}"
    );
    match (r1, r2) {
        (Ok(t1), Ok(t2)) => {
            assert_eq!(t1.id, t2.id, "concurrent idempotency mismatch for {rid}");
            let id = t1.id.to_string();
            if let Some(prev) = state.seen_req_ids.get(&rid) {
                assert_eq!(prev, &id);
            } else {
                state.seen_req_ids.insert(rid, id.clone());
            }
            state.tx_amounts.entry(id.clone()).or_insert_with(|| {
                state.tx_ids.push(id);
                (wid.into(), Decimal::from(amount))
            });
        }
        (Err(e1), Err(e2)) => {
            assert!(
                matches!(e1, TxError::Ledger(LedgerError::InsufficientBalance { .. })),
                "unexpected concurrent initiate error 1: {e1:?}"
            );
            assert!(
                matches!(e2, TxError::Ledger(LedgerError::InsufficientBalance { .. })),
                "unexpected concurrent initiate error 2: {e2:?}"
            );
        }
        (Ok(_), Err(_)) | (Err(_), Ok(_)) => {}
    }
}

async fn step_concurrent_cancel_and_confirm(engine: &Engine, state: &mut RunState, tx_idx: usize) {
    if state.tx_ids.is_empty() {
        return;
    }
    let tid = pick(&state.tx_ids, tx_idx);
    let before = engine
        .store
        .get_transaction("v1", tid)
        .await
        .expect("get")
        .expect("exists");
    let possible_mint = incoming_mint_delta(engine, &before, &state.tx_amounts, tid).await;
    let (r1, r2) = tokio::join!(
        engine.transition_transaction_guarded(
            "v1",
            tid,
            V2TransactionStateEnum::Canceled,
            TransitionGuard::NonTerminal,
            None,
            None,
            Some("race cancel".into()),
        ),
        engine.transition_transaction_guarded(
            "v1",
            tid,
            V2TransactionStateEnum::Confirmed,
            TransitionGuard::NonTerminal,
            None,
            None,
            None,
        ),
    );
    if is_terminal_state(&before.state) {
        assert!(matches!(r1, Err(TxError::FailedPrecondition(_))));
        assert!(matches!(r2, Err(TxError::FailedPrecondition(_))));
    } else {
        match (&r1, &r2) {
            (Ok(_), Err(TxError::FailedPrecondition(_))) => {}
            (Err(TxError::FailedPrecondition(_)), Ok(_)) => {
                state.expected_supply += possible_mint;
            }
            other => {
                assert!(
                    matches!(
                        other,
                        (Ok(_), Err(TxError::FailedPrecondition(_)))
                            | (Err(TxError::FailedPrecondition(_)), Ok(_))
                    ),
                    "concurrent cancel vs confirm violated mutual exclusion: {other:?}"
                );
            }
        }
    }
}

async fn step_force_fail(engine: &Engine, tx_ids: &[String], tx_idx: usize, variant: u8) {
    if tx_ids.is_empty() {
        return;
    }
    let target = *pick(&FAIL_STATES, usize::from(variant));
    let tid = pick(tx_ids, tx_idx);
    let _ = engine
        .transition_transaction("v1", tid, target, None, None, Some("forced fail".into()))
        .await
        .expect("force fail");
}

async fn run_sequence(ops: Vec<Op>) {
    let (engine, wallet_addrs) = setup_engine().await;
    let mut state = RunState {
        expected_supply: Decimal::from(200),
        tx_ids: Vec::new(),
        tx_amounts: HashMap::new(),
        seen_req_ids: HashMap::new(),
    };

    for op in ops {
        match op {
            Op::Initiate {
                src_wallet,
                dest,
                amount,
                req_slot,
            } => step_initiate(&engine, &mut state, src_wallet, dest, amount, req_slot).await,
            Op::Vote {
                tx_idx,
                voter,
                approve,
            } => step_vote(&engine, &state.tx_ids, tx_idx, voter, approve).await,
            Op::Cancel { tx_idx } => {
                step_guarded_transition(
                    &engine,
                    &state.tx_ids,
                    tx_idx,
                    V2TransactionStateEnum::Canceled,
                    Some("canceled".into()),
                )
                .await;
            }
            Op::Publish { tx_idx } => {
                step_guarded_transition(
                    &engine,
                    &state.tx_ids,
                    tx_idx,
                    V2TransactionStateEnum::Published,
                    None,
                )
                .await;
            }
            Op::ForceConfirm { tx_idx } => step_force_confirm(&engine, &mut state, tx_idx).await,
            Op::ForceFail { tx_idx, variant } => {
                step_force_fail(&engine, &state.tx_ids, tx_idx, variant).await;
            }
            Op::ExternalTransfer {
                from_ext,
                to_wallet,
                to_idx,
                amount,
                confirm,
            } => {
                step_external_transfer(
                    &engine,
                    &wallet_addrs,
                    &mut state,
                    from_ext,
                    to_wallet,
                    to_idx,
                    amount,
                    confirm,
                )
                .await;
            }
            Op::SetNote { tx_idx } => step_set_note(&engine, &state.tx_ids, tx_idx).await,
            Op::ConcurrentIdempotentInitiate {
                src_wallet,
                dest,
                amount,
                req_slot,
            } => {
                Box::pin(step_concurrent_idempotent_initiate(
                    &engine, &mut state, src_wallet, dest, amount, req_slot,
                ))
                .await;
            }
            Op::ConcurrentCancelAndConfirm { tx_idx } => {
                step_concurrent_cancel_and_confirm(&engine, &mut state, tx_idx).await;
            }
        }
        check_invariants(
            &engine,
            state.expected_supply,
            &state.tx_ids,
            &state.tx_amounts,
        )
        .await;
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 64,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn ledger_and_lifecycle_invariants_hold_across_random_and_concurrent_sequences(
        ops in prop::collection::vec(arb_op(), 1..30)
    ) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        rt.block_on(run_sequence(ops));
    }
}
