//! Unit tests for core `utila-mock` modules (auth, config, telemetry, faults, webhooks, API errors).

#![forbid(clippy::too_many_lines)]
#![allow(clippy::unwrap_used, reason = "unit tests assert with unwrap")]

use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::IntoResponse as _;
use chrono::{DateTime, Duration, Utc};
use clap::Parser as _;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use rsa::pkcs8::{DecodePrivateKey as _, EncodePublicKey as _, LineEnding};
use rsa::RsaPrivateKey;
use serde::Serialize;
use serde_json::json;
use utila_mock::api::v2::balances::{scale_decimal_string, to_base_units};
use utila_mock::api::{ApiErr, ControlErr};
use utila_mock::auth::*;
use utila_mock::config::*;
use utila_mock::engine::ledger::LedgerError;
use utila_mock::engine::transactions::TxError;
use utila_mock::faults::*;
use utila_mock::filter::FilterError;
use utila_mock::telemetry::*;
use utila_mock::version;
use utila_mock::webhooks::*;
use utilars::webhook::{verify_with_key, Event, TransactionState, WebhookKey};
use utilars::wire::V2TransactionStateEnum;

#[test]
fn version_is_non_empty() {
    assert_ne!(version(), "");
}
const TEST_KEY_PEM: &str = include_str!("../../utilars/tests/test_key.pem");

#[derive(Serialize)]
struct TestClaims<'a> {
    sub: &'a str,
    aud: &'a str,
    exp: i64,
}

fn pub_pem() -> String {
    let priv_key = RsaPrivateKey::from_pkcs8_pem(TEST_KEY_PEM).unwrap();
    priv_key
        .to_public_key()
        .to_public_key_pem(LineEnding::LF)
        .unwrap()
}

fn sign_jwt(sub: &str, aud: &str, exp: i64) -> String {
    let key = EncodingKey::from_rsa_pem(TEST_KEY_PEM.as_bytes()).unwrap();
    jsonwebtoken::encode(
        &Header::new(Algorithm::RS256),
        &TestClaims { sub, aud, exp },
        &key,
    )
    .unwrap()
}

#[test]
fn permissive_mode_accepts_any_bearer_and_rejects_missing() {
    let t0 = DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(t0));
    let cfg = AuthConfig {
        strict: false,
        public_key_pem: None,
        jwt_audience: DEFAULT_JWT_AUDIENCE.into(),
        jwt_subject: None,
    };
    assert_eq!(
        authenticate(Some("Bearer anything"), &cfg, &clock)
            .unwrap()
            .subject,
        "anything"
    );
    assert_eq!(
        authenticate(Some("bEaReR mixed-case"), &cfg, &clock)
            .unwrap()
            .subject,
        "mixed-case"
    );
    let jwt = sign_jwt("alice@utila.local", DEFAULT_JWT_AUDIENCE, t0.timestamp());
    assert_eq!(
        authenticate(Some(&format!("Bearer {jwt}")), &cfg, &clock)
            .unwrap()
            .subject,
        "alice@utila.local"
    );
    let _ = authenticate(None, &cfg, &clock).unwrap_err();
    let _ = authenticate(Some("Basic abc"), &cfg, &clock).unwrap_err();
}

#[test]
fn strict_mode_verifies_signature_exp_aud_and_sub() {
    let t0 = DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let fake = FakeClock::new(t0);
    let clock: Arc<dyn Clock> = Arc::new(fake.clone());
    let cfg = AuthConfig {
        strict: true,
        public_key_pem: Some(pub_pem()),
        jwt_audience: DEFAULT_JWT_AUDIENCE.into(),
        jwt_subject: Some("sa@vault.utilaserviceaccount.io".into()),
    };

    let valid = sign_jwt(
        "sa@vault.utilaserviceaccount.io",
        DEFAULT_JWT_AUDIENCE,
        (t0 + Duration::minutes(5)).timestamp(),
    );
    let principal = authenticate(Some(&format!("Bearer {valid}")), &cfg, &clock).unwrap();
    assert_eq!(principal.subject, "sa@vault.utilaserviceaccount.io");

    // Advance past exp -> rejected.
    fake.advance(Duration::minutes(10));
    let _ = authenticate(Some(&format!("Bearer {valid}")), &cfg, &clock).unwrap_err();

    // Wrong subject -> rejected.
    fake.set(t0);
    let wrong_sub = sign_jwt(
        "other@vault.utilaserviceaccount.io",
        DEFAULT_JWT_AUDIENCE,
        (t0 + Duration::minutes(5)).timestamp(),
    );
    let _ = authenticate(Some(&format!("Bearer {wrong_sub}")), &cfg, &clock).unwrap_err();

    // Wrong audience -> rejected.
    let wrong_aud = sign_jwt(
        "sa@vault.utilaserviceaccount.io",
        "https://wrong.example/",
        (t0 + Duration::minutes(5)).timestamp(),
    );
    let _ = authenticate(Some(&format!("Bearer {wrong_aud}")), &cfg, &clock).unwrap_err();
}
#[test]
fn cli_defaults_and_overrides() {
    let cli = Cli::parse_from(["utila-mock"]);
    assert_eq!(cli.host, "127.0.0.1");
    assert_eq!(cli.port, 8080);
    assert_eq!(cli.db, "sqlite::memory:");
    assert_eq!(cli.mode, TxMode::Auto);
    assert_eq!(cli.jwt_audience, DEFAULT_JWT_AUDIENCE);
    assert!(!cli.strict_auth);
    assert_eq!(cli.log_format, LogFormat::Pretty);

    let rc = cli.runtime_config();
    assert_eq!(rc.tx_mode, TxMode::Auto);
    assert_eq!(rc.tx_delay_ms, 0);
    assert!(!rc.no_balance_check);

    let custom = Cli::parse_from([
        "utila-mock",
        "--host",
        "0.0.0.0",
        "--port",
        "9090",
        "--db",
        "postgres://localhost/test",
        "--mode",
        "manual",
        "--tx-delay-ms",
        "250",
        "--strict-auth",
        "--jwt-subject",
        "sa@vault.utilaserviceaccount.io",
        "--log-format",
        "json",
    ]);
    assert_eq!(custom.host, "0.0.0.0");
    assert_eq!(custom.port, 9090);
    assert_eq!(DbBackend::from_url(&custom.db), DbBackend::Postgres);
    assert_eq!(custom.mode, TxMode::Manual);
    assert_eq!(custom.tx_delay_ms, 250);
    assert!(custom.strict_auth);
    assert_eq!(
        custom.jwt_subject.as_deref(),
        Some("sa@vault.utilaserviceaccount.io")
    );
    assert_eq!(custom.log_format, LogFormat::Json);
}

#[test]
fn db_backend_classification() {
    assert_eq!(DbBackend::from_url("sqlite::memory:"), DbBackend::Memory);
    assert_eq!(
        DbBackend::from_url("sqlite://file:test?mode=memory"),
        DbBackend::Memory
    );
    assert_eq!(DbBackend::from_url("sqlite://test.db"), DbBackend::Sqlite);
    assert_eq!(
        DbBackend::from_url("postgres://user:pass@host/db"),
        DbBackend::Postgres
    );
    assert_eq!(
        DbBackend::from_url("postgresql://localhost/db"),
        DbBackend::Postgres
    );
}

#[test]
fn config_patch_applies_and_clears_optional_threshold() {
    let mut cfg = RuntimeConfig::default();
    let patch: ConfigPatch = serde_json::from_str(
        r#"{
                "txMode": "manual",
                "txDelayMs": 50,
                "pauseAtState": "AWAITING_SIGNATURE",
                "noBalanceCheck": true,
                "approvalQuorum": 3,
                "autoDeclineAbove": { "asset": "assets/native.ethereum-mainnet", "amount": "10" },
                "amlRules": { "blockedAddresses": ["0xdead"], "action": "ALERT" }
            }"#,
    )
    .unwrap();
    cfg.apply_patch(&patch);
    assert_eq!(cfg.tx_mode, TxMode::Manual);
    assert_eq!(cfg.tx_delay_ms, 50);
    assert_eq!(
        cfg.pause_at_state,
        V2TransactionStateEnum::AwaitingSignature
    );
    assert!(cfg.no_balance_check);
    assert_eq!(cfg.approval_quorum, 3);
    assert_eq!(cfg.auto_decline_above.as_ref().unwrap().amount, "10");
    assert_eq!(cfg.aml_rules.action, AmlAction::Alert);

    // Explicit `null` clears autoDeclineAbove while leaving other fields untouched.
    let clear: ConfigPatch = serde_json::from_str(r#"{ "autoDeclineAbove": null }"#).unwrap();
    cfg.apply_patch(&clear);
    assert!(cfg.auto_decline_above.is_none());
    assert_eq!(cfg.approval_quorum, 3);
    let serialized_set = serde_json::to_string(&patch).unwrap();
    assert!(serialized_set.contains("autoDeclineAbove"));
    let serialized_clear = serde_json::to_string(&clear).unwrap();
    assert!(serialized_clear.contains("null"));
}

#[test]
fn fake_clock_advances_and_sets_deterministically() {
    let t0 = DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let clock = FakeClock::new(t0);
    assert_eq!(clock.now_utc(), t0);
    clock.advance(Duration::seconds(90));
    assert_eq!(clock.now_utc(), t0 + Duration::seconds(90));
    let t1 = t0 + Duration::hours(5);
    clock.set(t1);
    assert_eq!(clock.now_utc(), t1);
    // SystemClock returns a sane non-epoch timestamp.
    assert!(SystemClock.now_utc().timestamp() > 0);
}
#[test]
fn init_pretty_and_json_without_otlp_do_not_panic() {
    let g1 = init(LogFormat::Pretty, None).unwrap();
    drop(g1);
    let g2 = init(LogFormat::Json, Some("")).unwrap();
    drop(g2);
}

#[tokio::test]
async fn init_with_otlp_endpoint_builds_and_shuts_down_guard() {
    let guard = init(LogFormat::Json, Some("http://127.0.0.1:4318")).unwrap();
    assert!(guard.has_provider());
    drop(guard);
}
#[tokio::test]
async fn counted_http_fault_expires_after_remaining_hits() {
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Utc::now()));
    let reg = FaultRegistry::new();
    let rule = reg
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch {
                    method: Some("POST".into()),
                    path_pattern: Some("/v2/vaults/*/transactions:initiate".into()),
                    ..FaultMatch::default()
                },
                action: FaultAction::Http {
                    status: Some(429),
                    code: Some(8),
                    message: Some("rate limit".into()),
                    delay_ms: 0,
                },
                remaining: Some(2),
            },
            &clock,
        )
        .await;
    let ctx = FaultContext {
        method: Some("POST"),
        path: Some("/v2/vaults/v1/transactions:initiate"),
        ..FaultContext::default()
    };
    assert!(matches!(
        reg.trigger(&ctx, |a| matches!(a, FaultAction::Http { .. }))
            .await,
        Some(FaultAction::Http {
            status: Some(429),
            ..
        })
    ));
    assert!(reg
        .trigger(&ctx, |a| matches!(a, FaultAction::Http { .. }))
        .await
        .is_some());
    assert!(reg
        .trigger(&ctx, |a| matches!(a, FaultAction::Http { .. }))
        .await
        .is_none());
    assert!(reg.remove(&rule.id).await);
    assert!(!reg.remove(&rule.id).await);
}

#[tokio::test]
async fn domain_tx_and_webhook_faults_match_scoped_fields() {
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Utc::now()));
    let reg = FaultRegistry::new();
    let _ = reg
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch {
                    vault_id: Some("v1".into()),
                    asset: Some("assets/native.ethereum-mainnet".into()),
                    destination_address: Some("0xDEAD".into()),
                    ..FaultMatch::default()
                },
                action: FaultAction::TxOutcome {
                    state: V2TransactionStateEnum::MinedFailed,
                    error: Some("reverted".into()),
                },
                remaining: None,
            },
            &clock,
        )
        .await;
    let hit = FaultContext {
        vault_id: Some("v1"),
        asset: Some("native.ethereum-mainnet"),
        destination_address: Some("0xdead"),
        ..FaultContext::default()
    };
    assert!(matches!(
        reg.trigger(&hit, |a| matches!(a, FaultAction::TxOutcome { .. }))
            .await,
        Some(FaultAction::TxOutcome {
            state: V2TransactionStateEnum::MinedFailed,
            ..
        })
    ));
    let miss = FaultContext {
        vault_id: Some("v2"),
        ..hit
    };
    assert!(reg
        .trigger(&miss, |a| matches!(a, FaultAction::TxOutcome { .. }))
        .await
        .is_none());
    reg.clear().await;
    assert_eq!(reg.list(), Vec::<FaultRule>::new());

    // Exercise default_dup_count, glob_match wildcards, and remaining FaultMatch fields.
    let dup: FaultAction = serde_json::from_str(r#"{"kind":"webhook_duplicate"}"#).unwrap();
    assert_eq!(dup, FaultAction::WebhookDuplicate { count: 2 });
    assert!(glob_match("/v2/*/wallets/*", "/v2/vaults/v1/wallets/w1"));
    assert!(!glob_match("/v2/*/wallets/*", "/v1/vaults/v1/wallets/w1"));
    assert!(!glob_match("/v2/*/wallets/*", "/v2/vaults/v1/other/w1"));
    assert!(!glob_match("/v2/*/wallets", "/v2/vaults/v1/other"));
    assert!(glob_match("/v2/vaults", "/v2/vaults/v1"));

    let rule = FaultMatch {
        method: Some("POST".into()),
        path_pattern: Some("/v2/*".into()),
        vault_id: Some("v1".into()),
        wallet_id: Some("w1".into()),
        asset: Some("native.ethereum-mainnet".into()),
        destination_address: Some("0x1".into()),
        event_types: Some(vec!["TRANSACTION_CREATED".into()]),
    };
    assert!(!matches_rule(&rule, &FaultContext::default()));
    assert!(!matches_rule(
        &rule,
        &FaultContext {
            method: Some("POST"),
            ..FaultContext::default()
        }
    ));
    assert!(!matches_rule(
        &rule,
        &FaultContext {
            method: Some("POST"),
            path: Some("/v2/x"),
            vault_id: Some("v1"),
            ..FaultContext::default()
        }
    ));
    assert!(!matches_rule(
        &rule,
        &FaultContext {
            method: Some("POST"),
            path: Some("/v2/x"),
            vault_id: Some("v1"),
            wallet_id: Some("w1"),
            asset: Some("native.ethereum-mainnet"),
            destination_address: Some("0x1"),
            event_type: Some("OTHER"),
        }
    ));
}
#[tokio::test]
async fn emitted_webhook_verifies_with_utilars_webhook_key() {
    let dispatcher = WebhookDispatcher::new(Some(TEST_KEY_PEM)).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Utc::now()));
    let faults = FaultRegistry::new();

    let delivered = dispatcher
        .emit(
            "v1",
            "TRANSACTION_STATE_UPDATED",
            "TRANSACTION",
            "vaults/v1/transactions/tx1",
            Some(json!({ "transactionStateUpdated": { "newState": "CONFIRMED" } })),
            &faults,
            &clock,
        )
        .await;
    assert_eq!(delivered.len(), 1);
    let rec = delivered.first().unwrap();
    assert_eq!(rec.status, WebhookDeliveryStatus::Recorded);

    let key = WebhookKey::from_pem(dispatcher.public_key_pem()).unwrap();
    let raw = serde_json::to_vec(&rec.payload).unwrap();
    let verified = verify_with_key(&raw, &rec.signature_header, &key).unwrap();
    let event = Event::parse(verified).unwrap();
    assert!(matches!(
        event,
        Event::TransactionStateUpdated {
            new_state: TransactionState::Confirmed,
            ..
        }
    ));

    // Replaying a recorded delivery with no URL returns NoTarget; missing ID returns NotFound.
    assert_eq!(
        dispatcher.replay(&rec.id, &clock).await.unwrap_err(),
        ReplayError::NoTarget
    );
    assert_eq!(
        dispatcher.replay("nope", &clock).await.unwrap_err(),
        ReplayError::NotFound
    );
}

#[tokio::test]
async fn webhook_drop_and_bad_signature_faults_apply() {
    let dispatcher = WebhookDispatcher::new(Some(TEST_KEY_PEM)).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Utc::now()));
    let faults = FaultRegistry::new();

    let _ = faults
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch {
                    event_types: Some(vec!["TRANSACTION_CREATED".into()]),
                    ..FaultMatch::default()
                },
                action: FaultAction::WebhookDrop,
                remaining: Some(1),
            },
            &clock,
        )
        .await;
    let dropped = dispatcher
        .emit(
            "v1",
            "TRANSACTION_CREATED",
            "TRANSACTION",
            "vaults/v1/transactions/tx1",
            None,
            &faults,
            &clock,
        )
        .await;
    assert_eq!(
        dropped.first().unwrap().status,
        WebhookDeliveryStatus::Dropped
    );

    let _ = faults
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch::default(),
                action: FaultAction::WebhookBadSignature,
                remaining: Some(1),
            },
            &clock,
        )
        .await;
    let bad = dispatcher
        .emit(
            "v1",
            "TRANSACTION_CREATED",
            "TRANSACTION",
            "vaults/v1/transactions/tx2",
            None,
            &faults,
            &clock,
        )
        .await;
    let key = WebhookKey::from_pem(dispatcher.public_key_pem()).unwrap();
    let raw = serde_json::to_vec(&bad.first().unwrap().payload).unwrap();
    let _ = verify_with_key(&raw, &bad.first().unwrap().signature_header, &key).unwrap_err();
}

#[tokio::test(start_paused = true)]
async fn webhook_delay_advances_deterministically_with_paused_clock() {
    let dispatcher = WebhookDispatcher::new(Some(TEST_KEY_PEM)).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Utc::now()));
    let faults = FaultRegistry::new();
    let _ = faults
        .add(
            CreateFaultRequest {
                match_rule: FaultMatch::default(),
                action: FaultAction::WebhookDelay { delay_ms: 5_000 },
                remaining: Some(1),
            },
            &clock,
        )
        .await;
    let start = tokio::time::Instant::now();
    let delivered = dispatcher
        .emit(
            "v1",
            "TRANSACTION_CREATED",
            "TRANSACTION",
            "vaults/v1/transactions/tx-delay",
            None,
            &faults,
            &clock,
        )
        .await;
    assert_eq!(delivered.len(), 1);
    assert!(start.elapsed() >= std::time::Duration::from_secs(5));
}
#[test]
fn api_err_conversions_map_to_expected_http_statuses() {
    assert_eq!(
        ApiErr::from(anyhow::anyhow!("boom")).status,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        ApiErr::from(FilterError {
            offset: 0,
            message: "bad".into()
        })
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        ApiErr::from(LedgerError::InvalidAmount("x".into())).status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        ApiErr::from(LedgerError::InsufficientBalance {
            asset: "eth".into(),
            available: rust_decimal::Decimal::ZERO,
            required: rust_decimal::Decimal::ONE,
        })
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        ApiErr::from(LedgerError::Conflict).status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        ApiErr::from(LedgerError::Storage(anyhow::anyhow!("db"))).status,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    for (err, expected) in [
        (ApiErr::invalid_argument("a"), StatusCode::BAD_REQUEST),
        (ApiErr::not_found("b"), StatusCode::NOT_FOUND),
        (
            ApiErr::failed_precondition("c"),
            StatusCode::PRECONDITION_FAILED,
        ),
        (ApiErr::from(LedgerError::Conflict), StatusCode::CONFLICT),
        (ApiErr::unimplemented("/x"), StatusCode::NOT_IMPLEMENTED),
        (ApiErr::unauthenticated("d"), StatusCode::UNAUTHORIZED),
        (ApiErr::internal("e"), StatusCode::INTERNAL_SERVER_ERROR),
    ] {
        assert_eq!(ControlErr(err).into_response().status(), expected);
    }
    assert_eq!(
        ApiErr::from(TxError::NotFound("tx".into())).status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        ApiErr::from(TxError::InvalidArgument("bad".into())).status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        ApiErr::from(TxError::FailedPrecondition("ext".into())).status,
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        ApiErr::from(TxError::Internal(anyhow::anyhow!("err"))).status,
        StatusCode::INTERNAL_SERVER_ERROR
    );
}
#[test]
fn to_base_units_handles_normal_and_overflow_decimals() {
    assert_eq!(to_base_units("10", 18), "10000000000000000000");
    assert_eq!(to_base_units("1.5", 6), "1500000");
    assert_eq!(to_base_units("0", 18), "0");
    assert_eq!(
        to_base_units("10000000000000000000", 18),
        "10000000000000000000000000000000000000"
    );
    assert_eq!(scale_decimal_string("0.00", 2), "0");
    assert_eq!(scale_decimal_string("1.23456", 3), "1234");
}
