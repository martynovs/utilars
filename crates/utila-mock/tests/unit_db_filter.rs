//! Unit tests for `utila-mock` storage, address generation, and AIP-160 filter parsing/evaluation.

#![forbid(clippy::too_many_lines)]
#![allow(clippy::unwrap_used, reason = "unit tests assert with unwrap")]

use chrono::{DateTime, Utc};
use utila_mock::config::DbBackend;
use utila_mock::db::address::*;
use utila_mock::db::*;
use utila_mock::filter::*;
use utila_mock::filter_eval::*;

#[tokio::test]
async fn sqlite_memory_runs_migrations_and_seeds_default_catalog() {
    let store = Store::connect("sqlite::memory:").await.unwrap();
    assert_eq!(store.backend(), DbBackend::Memory);
    assert!(format!("{store:?}").contains("Memory"));
    let nets = store.list_networks().await.unwrap();
    assert!(nets.iter().any(|n| n.id == "ethereum-mainnet"));
    let eth = store
        .get_asset("assets/native.ethereum-mainnet")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(eth.symbol, "ETH");
    assert_eq!(eth.decimals, 18);
}

#[tokio::test]
async fn file_sqlite_persists_vaults_across_reopen() {
    let path = std::env::temp_dir().join(format!(
        "utila-mock-db-{}.sqlite",
        uuid::Uuid::new_v4().simple()
    ));
    let url = format!("sqlite://{}", path.display());
    let ts = DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    {
        let store = Store::connect(&url).await.unwrap();
        assert_eq!(store.backend(), DbBackend::Sqlite);
        store
            .upsert_vault(&VaultRow {
                id: "v1".into(),
                display_name: "Persisted Vault".into(),
                created_at: ts,
            })
            .await
            .unwrap();
    }
    {
        let store = Store::connect(&url).await.unwrap();
        let v = store.get_vault("v1").await.unwrap().unwrap();
        assert_eq!(v.display_name, "Persisted Vault");
        assert_eq!(v.created_at, ts);
        assert_eq!(store.list_vaults().await.unwrap().len(), 1);
        store.reset(true).await.unwrap();
        assert_eq!(store.list_vaults().await.unwrap(), Vec::<VaultRow>::new());
        assert!(store
            .get_network("ethereum-mainnet")
            .await
            .unwrap()
            .is_some());
        store.reset(false).await.unwrap();
        assert!(store
            .get_network("ethereum-mainnet")
            .await
            .unwrap()
            .is_none());
    }
    drop(std::fs::remove_file(&path));
}

#[tokio::test]
async fn postgres_unreachable_url_returns_error() {
    let err = Store::connect("postgres://:bad-port/utila")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("connect database"));
}

#[test]
fn postgres_dialect_helpers_and_sqlite_url_normalization() {
    assert_eq!(
        <sqlx::Postgres as DbDialect>::sql("SELECT * FROM t WHERE a = ? AND b = ?"),
        "SELECT * FROM t WHERE a = $1 AND b = $2"
    );
    assert_eq!(
        <sqlx::Postgres as DbDialect>::rows_affected(&sqlx::postgres::PgQueryResult::default()),
        0
    );
    let dec = <sqlx::Postgres as DbDialect>::encode_amount("12.3400");
    assert_eq!(<sqlx::Postgres as DbDialect>::decode_amount(dec), "12.34");
    assert_eq!(
        normalize_sqlite_url("sqlite://a.db?cache=shared", DbBackend::Sqlite),
        "sqlite://a.db?cache=shared&mode=rwc"
    );
    assert_eq!(
        normalize_sqlite_url("sqlite://a.db?mode=ro", DbBackend::Sqlite),
        "sqlite://a.db?mode=ro"
    );
}

#[tokio::test]
async fn roundtrips_webhooks_and_jsonb_deliveries() {
    use utila_mock::webhooks::{WebhookDelivery, WebhookDeliveryStatus, WebhookTarget};

    let store = Store::connect("sqlite::memory:").await.unwrap();
    let now = Utc::now();

    store
        .upsert_webhook(&WebhookTarget {
            id: "wh-1".into(),
            url: "http://127.0.0.1:9999/hook".into(),
            vault_id: Some("v1".into()),
            event_types: Some(vec![
                "TRANSACTION_CREATED".into(),
                "TRANSACTION_STATE_UPDATED".into(),
            ]),
            enabled: true,
            created_at: now,
        })
        .await
        .unwrap();
    let hooks = store.list_webhook_rows().await.unwrap();
    assert_eq!(hooks.len(), 1);
    assert_eq!(
        hooks[0].event_types.as_deref(),
        Some(
            &[
                "TRANSACTION_CREATED".to_string(),
                "TRANSACTION_STATE_UPDATED".to_string()
            ][..]
        )
    );

    let payload = serde_json::json!({
        "event": "TRANSACTION_CREATED",
        "nested": { "amount": "42.5", "ok": true }
    });
    store
        .upsert_webhook_delivery(&WebhookDelivery {
            id: "del-1".into(),
            webhook_id: Some("wh-1".into()),
            url: Some("http://127.0.0.1:9999/hook".into()),
            vault_id: "v1".into(),
            event_type: "TRANSACTION_CREATED".into(),
            resource: "vaults/v1/transactions/tx1".into(),
            status: WebhookDeliveryStatus::Delivered,
            http_status: Some(200),
            attempts: 1,
            signature_header: "sig".into(),
            payload: payload.clone(),
            error: None,
            created_at: now,
            delivered_at: Some(now),
        })
        .await
        .unwrap();
    let deliveries = store.list_webhook_delivery_rows().await.unwrap();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].payload, payload);
}

#[tokio::test]
async fn roundtrips_all_fault_rule_variants() {
    use utila_mock::faults::{FaultAction, FaultMatch, FaultRule};
    use utilars::wire::V2TransactionStateEnum;

    let store = Store::connect("sqlite::memory:").await.unwrap();
    let now = Utc::now();
    let actions = [
        FaultAction::Http {
            status: Some(503),
            code: Some(14),
            message: Some("unavailable".into()),
            delay_ms: 5,
        },
        FaultAction::TxOutcome {
            state: V2TransactionStateEnum::Failed,
            error: Some("boom".into()),
        },
        FaultAction::TxStall {
            at_state: V2TransactionStateEnum::Signed,
        },
        FaultAction::AuthReject {
            message: Some("denied".into()),
        },
        FaultAction::WebhookDrop,
        FaultAction::WebhookDelay { delay_ms: 10 },
        FaultAction::WebhookDuplicate { count: 3 },
        FaultAction::WebhookBadSignature,
    ];
    for (i, action) in actions.into_iter().enumerate() {
        store
            .upsert_fault_rule(&FaultRule {
                id: format!("f-{i}"),
                match_rule: FaultMatch {
                    method: Some("POST".into()),
                    path_pattern: Some("/v2/.*".into()),
                    vault_id: Some("v1".into()),
                    wallet_id: None,
                    asset: None,
                    destination_address: None,
                    event_types: Some(vec!["TRANSACTION_CREATED".into()]),
                },
                action,
                remaining: Some(2),
                hits: 1,
                created_at: now,
            })
            .await
            .unwrap();
    }
    let rules = store.list_fault_rule_rows().await.unwrap();
    assert_eq!(rules.len(), 8);
    assert_eq!(
        rules[0].match_rule.event_types.as_deref(),
        Some(&["TRANSACTION_CREATED".to_string()][..])
    );
    assert!(store.delete_fault_rule_row("f-0").await.unwrap());
    store.clear_fault_rule_rows().await.unwrap();
    assert_eq!(store.list_fault_rule_rows().await.unwrap().len(), 0);
}
#[test]
fn generates_chain_valid_deterministic_addresses() {
    let evm1 = generate_address("EVM", false, "w1:0");
    let evm2 = generate_address("EVM", false, "w1:0");
    assert_eq!(evm1, evm2);
    assert!(evm1.starts_with("0x"));
    assert_eq!(evm1.len(), 42);
    assert!(evm1.chars().skip(2).all(|c| c.is_ascii_hexdigit()));

    let btc_main = generate_address("BITCOIN", false, "w1:0");
    assert!(btc_main.starts_with("bc1q"));
    assert_eq!(btc_main.len(), 42);

    let btc_test = generate_address("BITCOIN", true, "w1:0");
    assert!(btc_test.starts_with("tb1q"));
    assert_eq!(btc_test.len(), 42);

    let sol = generate_address("SOLANA", false, "w1:0");
    assert_eq!(sol.len(), 44);
    assert!(sol
        .bytes()
        .all(|b| b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz".contains(&b)));

    let tron = generate_address("TRON", false, "w1:0");
    assert!(tron.starts_with('T'));
    assert_eq!(tron.len(), 34);
}

#[test]
fn generates_deterministic_tx_hash() {
    let h1 = generate_tx_hash("v1:tx1");
    let h2 = generate_tx_hash("v1:tx1");
    assert_eq!(h1, h2);
    assert!(h1.starts_with("0x"));
    assert_eq!(h1.len(), 66);
}
#[test]
fn parses_utila_transaction_and_wallet_filters() {
    let e = parse(r#"state(CONFIRMED, MINED) AND from_wallet("vaults/v1/wallets/w1")"#).unwrap();
    assert!(matches!(e, Expr::And(_, _)));

    let w = parse(
        r#"(createTime > "2023-08-29T18:04:00Z" AND regex(displayName, "(?i)^my ")) OR -external"#,
    )
    .unwrap();
    assert!(matches!(w, Expr::Or(_, _)));

    let arch = parse("wallet_archived() AND NOT external").unwrap();
    assert!(matches!(arch, Expr::And(_, _)));

    let lbl =
        parse("has_label('324234') AND has_label('vaults/32423/walletLabels/567890')").unwrap();
    assert!(matches!(lbl, Expr::And(_, _)));

    let spam = parse("spam(false)").unwrap();
    assert!(matches!(spam, Expr::Call { name, .. } if name == "spam"));

    let net = parse("network(ethereum-mainnet) AND -external").unwrap();
    assert!(matches!(net, Expr::And(_, _)));
}

#[test]
fn reports_clear_parse_errors_with_offset() {
    assert_eq!(parse("").unwrap_err().offset, 0);
    assert!(parse("state(A, B")
        .unwrap_err()
        .message
        .contains("unclosed"));
    assert!(parse(r#"displayName = "unterminated"#)
        .unwrap_err()
        .message
        .contains("unterminated"));
    assert!(parse("a == 1 b").unwrap_err().message.contains("trailing"));
    assert!(parse("(a = 1").unwrap_err().message.contains("unclosed"));
    assert!(parse("(a = 1 x").unwrap_err().message.contains("closing"));
    assert!(parse("a @ b").unwrap_err().message.contains("unexpected"));
    assert!(parse("= 1").unwrap_err().message.contains("expected"));
    assert!(parse("NOT ").unwrap_err().message.contains("expected"));
    assert!(parse("a =").unwrap_err().message.contains("expected"));
    assert!(parse("a = (").unwrap_err().message.contains("literal"));
    assert!(parse("f(a b)").unwrap_err().message.contains("expected"));
    assert!(parse(r#"a = "abc\"#)
        .unwrap_err()
        .message
        .contains("escape"));
    let _ = parse(r#"a = "hi\"there" AND b <= 2 AND c >= 3 AND d < 4"#).unwrap();
    assert_eq!(Value::Bool(true).as_str(), "true");
    assert_eq!(Value::Bool(false).as_str(), "false");
    assert_eq!(Value::Bool(true).as_bool(), Some(true));
    assert_eq!(Value::Str("true".into()).as_bool(), Some(true));
    assert_eq!(Value::Str("false".into()).as_bool(), Some(false));
    assert_eq!(Value::Ident("nope".into()).as_bool(), None);
    assert!(format!(
        "{}",
        FilterError {
            offset: 1,
            message: "x".into()
        }
    )
    .contains("byte 1"));
}

#[test]
fn compare_str_and_regex_helpers_work() {
    assert!(compare_str("2026-02-01", CompOp::Gt, "2026-01-01"));
    assert!(compare_str("abc", CompOp::Eq, "abc"));
    assert!(compare_str("abc", CompOp::Ne, "def"));
    assert!(compare_str("a", CompOp::Lt, "b"));
    assert!(compare_str("a", CompOp::Le, "a"));
    assert!(compare_str("b", CompOp::Ge, "b"));

    let args = vec![
        Value::Ident("displayName".into()),
        Value::Str("^My ".into()),
    ];
    let (field, re) = compile_regex(&args, 0).unwrap();
    assert_eq!(field, "displayName");
    assert!(re.is_match("My Wallet"));
    assert!(!re.is_match("Other"));

    let bad_args = vec![Value::Ident("displayName".into())];
    let _ = compile_regex(&bad_args, 5).unwrap_err();
    let bad_re = vec![Value::Ident("displayName".into()), Value::Str("[".into())];
    let _ = compile_regex(&bad_re, 5).unwrap_err();
}
#[test]
fn evaluates_wallet_filters() {
    let w = WalletRow {
        vault_id: "v1".into(),
        id: "w1".into(),
        display_name: "Treasury Hot".into(),
        external: false,
        archived: true,
        networks: vec![],
        created_at: chrono::DateTime::parse_from_rfc3339("2026-05-01T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc),
    };
    assert!(eval_wallet(&parse(r#"displayName = "Treasury Hot""#).unwrap(), &w).unwrap());
    assert!(eval_wallet(
        &parse(r#"regex(displayName, "(?i)^treasury")"#).unwrap(),
        &w
    )
    .unwrap());
    assert!(eval_wallet(&parse("-external AND wallet_archived()").unwrap(), &w).unwrap());
    assert!(!eval_wallet(&parse("has_label('lbl1')").unwrap(), &w).unwrap());
    assert!(eval_wallet(
        &parse(r#"createTime > "2026-01-01T00:00:00Z""#).unwrap(),
        &w
    )
    .unwrap());
    let _ = eval_wallet(&parse("bogusField = 'x'").unwrap(), &w).unwrap_err();
    let _ = eval_wallet(&parse("bogusFlag").unwrap(), &w).unwrap_err();
    let _ = eval_wallet(&parse("external = false").unwrap(), &w).unwrap();
    let _ = eval_wallet(&parse("external != true").unwrap(), &w).unwrap();
    let _ = eval_wallet(&parse("external = notabool").unwrap(), &w).unwrap_err();
    let _ = eval_wallet(&parse("external > true").unwrap(), &w).unwrap_err();
    let _ = eval_wallet(&parse("wallet_archived('extra')").unwrap(), &w).unwrap_err();
    let _ = eval_wallet(&parse("regex(other, 'a')").unwrap(), &w).unwrap_err();
    let _ = eval_wallet(&parse("unknown_fn('a')").unwrap(), &w).unwrap_err();
}

#[test]
fn evaluates_address_filters() {
    let a = WalletAddressRow {
        vault_id: "v1".into(),
        wallet_id: "w1".into(),
        id: "a1".into(),
        network: "networks/ethereum-mainnet".into(),
        address: "0xAbCd".into(),
        display_name: String::new(),
        created_at: chrono::DateTime::parse_from_rfc3339("2026-05-01T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc),
    };
    assert!(eval_address(
        &parse(r#"address("0xabcd") AND network("networks/ethereum-mainnet")"#).unwrap(),
        &a
    )
    .unwrap());
    assert!(eval_address(
        &parse(r#"address = "0xAbCd" OR network = "ethereum-mainnet""#).unwrap(),
        &a
    )
    .unwrap());
    let _ = eval_address(&parse("unknown_fn('x')").unwrap(), &a).unwrap_err();
    let _ = eval_address(&parse("address()").unwrap(), &a).unwrap_err();
    let _ = eval_address(&parse("bad = 'x'").unwrap(), &a).unwrap_err();
    let _ = eval_address(&parse("badFlag").unwrap(), &a).unwrap_err();
}

#[test]
fn evaluates_transaction_filters() {
    let tx = TxFilterRow {
        vault_id: "v1".into(),
        id: "tx1".into(),
        state: "CONFIRMED".into(),
        sub_type: "NATIVE_TRANSFER".into(),
        spam: false,
        created_at: chrono::DateTime::parse_from_rfc3339("2026-05-01T00:00:00.500+00:00")
            .unwrap()
            .with_timezone(&chrono::Utc),
        from_wallet: Some("vaults/v1/wallets/w1".into()),
        to_wallet: None,
        from_address: Some("0xAAA".into()),
        to_address: Some("0xBBB".into()),
        pending_approver: None,
        asset_id: Some("native.ethereum-mainnet".into()),
        sponsor: None,
        external_id: Some("ord-1".into()),
        tx_hash: Some("0x123".into()),
    };
    assert!(eval_transaction(
            &parse(
                r#"state(CONFIRMED,MINED) AND spam(false) AND from_wallet("vaults/v1/wallets/w1") AND from_address("0xaaa") AND to_address("0xbbb") AND asset("assets/native.ethereum-mainnet") AND external_id("ord-1") AND tx_hash("0x123") AND sub_type(NATIVE_TRANSFER) AND name("tx1") AND create_time > "2026-01-01" AND state = "CONFIRMED""#
            )
            .unwrap(),
            &tx
        )
        .unwrap());
    // RFC-3339 fractional +00:00 vs Z comparison (would fail under lexicographic compare_str)
    assert!(eval_transaction(
        &parse(r#"create_time > "2026-05-01T00:00:00Z""#).unwrap(),
        &tx
    )
    .unwrap());
    assert!(eval_transaction(
        &parse(r#"create_time = "2026-05-01T00:00:00.500Z""#).unwrap(),
        &tx
    )
    .unwrap());
    assert!(eval_transaction(
        &parse(r#"create_time != "2026-05-01T00:00:00Z""#).unwrap(),
        &tx
    )
    .unwrap());
    assert!(eval_transaction(
        &parse(r#"create_time < "2026-05-02T00:00:00Z""#).unwrap(),
        &tx
    )
    .unwrap());
    assert!(eval_transaction(
        &parse(r#"create_time <= "2026-05-01T00:00:00.500Z""#).unwrap(),
        &tx
    )
    .unwrap());
    assert!(eval_transaction(
        &parse(r#"create_time >= "2026-05-01T00:00:00.500Z""#).unwrap(),
        &tx
    )
    .unwrap());
    let _ =
        eval_transaction(&parse(r#"create_time > "not-a-timestamp""#).unwrap(), &tx).unwrap_err();
    assert!(!eval_transaction(
        &parse(r#"to_wallet("w2") OR pending_user_approval("u1") OR sponsor("s1")"#).unwrap(),
        &tx
    )
    .unwrap());
    let _ = eval_transaction(&parse("bogus('x')").unwrap(), &tx).unwrap_err();
    let _ = eval_transaction(&parse("spam(notabool)").unwrap(), &tx).unwrap_err();
    let _ = eval_transaction(&parse("badField = 'x'").unwrap(), &tx).unwrap_err();
    let _ = eval_transaction(&parse("badFlag").unwrap(), &tx).unwrap_err();
}
