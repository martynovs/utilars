//! Parity tests verifying that every route registered in `api::v2::routes` matches
//! `openapi/utila.v2.json` and dispatches to a real handler (not 405/501).

#![forbid(clippy::too_many_lines)]
#![allow(clippy::unwrap_used, reason = "integration tests assert with unwrap")]

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde::de::IgnoredAny;
use serde::Deserialize;
use tower::ServiceExt as _;
use utila_mock::auth::AuthConfig;
use utila_mock::config::{Clock, FakeClock, DEFAULT_JWT_AUDIENCE};
use utila_mock::db::Store;
use utila_mock::engine::Engine;
use utila_mock::webhooks::WebhookDispatcher;

const ROUTES_RS: &str = include_str!("../src/api/v2/routes.rs");
const BALANCES_RS: &str = include_str!("../src/api/v2/balances.rs");
const WALLETS_RS: &str = include_str!("../src/api/v2/wallets.rs");
const TRANSACTIONS_RS: &str = include_str!("../src/api/v2/transactions.rs");
const OPENAPI_JSON: &str = include_str!("../../../openapi/utila.v2.json");

#[derive(Debug, Clone)]
struct ParsedRoute {
    method: &'static str,
    path: String,
    post_action_fn: Option<String>,
}

#[derive(Deserialize)]
#[expect(
    clippy::zero_sized_map_values,
    reason = "serde IgnoredAny skips OpenAPI operation bodies without allocating"
)]
struct OpenApiPaths {
    paths: HashMap<String, HashMap<String, IgnoredAny>>,
}

fn normalize_params(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut in_brace = false;
    for ch in path.chars() {
        match ch {
            '{' => {
                in_brace = true;
                out.push_str("{}");
            }
            '}' => in_brace = false,
            _ if !in_brace => out.push(ch),
            _ => {}
        }
    }
    out
}

fn extract_quoted_arg(s: &str) -> Option<&str> {
    let start = s.find('"')? + 1;
    let rest = s.get(start..)?;
    let end = rest.find('"')?;
    rest.get(..end)
}

fn parse_router_functions(src: &str) -> HashMap<&str, Vec<&str>> {
    let mut fns: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut current: Option<&str> = None;
    let mut brace_depth = 0_usize;
    for line in src.lines() {
        let trimmed = line.trim();
        if current.is_none() {
            if let Some(rest) = trimmed
                .strip_prefix("pub fn ")
                .or_else(|| trimmed.strip_prefix("fn "))
            {
                if let Some(name) = rest.split('(').next() {
                    current = Some(name);
                    brace_depth = line
                        .matches('{')
                        .count()
                        .saturating_sub(line.matches('}').count());
                }
            }
            continue;
        }
        if let Some(name) = current {
            if trimmed.starts_with(".route(") || trimmed.starts_with(".nest(") {
                fns.entry(name).or_default().push(trimmed);
            }
            brace_depth = brace_depth
                .saturating_add(line.matches('{').count())
                .saturating_sub(line.matches('}').count());
            if brace_depth == 0 {
                current = None;
            }
        }
    }
    fns
}

fn extract_post_action_name(rest: &str) -> Option<String> {
    let idx = rest.find("_post_action)")?;
    let prefix = rest.get(..idx)?;
    let start = prefix.rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_')?;
    Some(format!("{}_post_action", prefix.get(start + 1..)?))
}

fn collect_routes(
    fns: &HashMap<&str, Vec<&str>>,
    fn_name: &str,
    prefix: &str,
    out: &mut Vec<ParsedRoute>,
) {
    let lines = fns
        .get(fn_name)
        .expect("nested router function not found in routes.rs");
    for &line in lines {
        if let Some(rest) = line.strip_prefix(".nest(") {
            let sub = extract_quoted_arg(rest).expect("nest path");
            let child = rest
                .rsplit(',')
                .next()
                .expect("nest child")
                .trim()
                .split('(')
                .next()
                .expect("child fn name");
            collect_routes(fns, child, &format!("{prefix}{sub}"), out);
        } else if let Some(rest) = line.strip_prefix(".route(") {
            let sub = extract_quoted_arg(rest).expect("route path");
            let full = format!("{prefix}{sub}");
            for (needle, method) in [
                ("get(", "GET"),
                ("post(", "POST"),
                ("put(", "PUT"),
                ("patch(", "PATCH"),
                ("delete(", "DELETE"),
            ] {
                if rest.contains(needle) {
                    let post_action_fn = if method == "POST" {
                        extract_post_action_name(rest)
                    } else {
                        None
                    };
                    out.push(ParsedRoute {
                        method,
                        path: full.clone(),
                        post_action_fn,
                    });
                }
            }
        }
    }
}

/// Extract custom-verb names handled by a `*_post_action` function from its source file.
fn handled_post_action_verbs(fn_name: &str) -> Vec<String> {
    let src = [BALANCES_RS, WALLETS_RS, TRANSACTIONS_RS]
        .into_iter()
        .find(|s| s.contains(&format!("pub async fn {fn_name}(")))
        .expect("post_action handler not found in api/v2/*.rs");
    let start = src
        .find(&format!("pub async fn {fn_name}("))
        .expect("fn start");
    let body = src.get(start..).expect("slice");
    let mut verbs = Vec::new();
    let mut depth = 0_usize;
    let mut entered = false;
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("if action != \"") {
            if let Some(v) = rest.split('"').next() {
                verbs.push(v.to_string());
            }
        } else if let Some((arm, _)) = trimmed.split_once("=>") {
            if arm.contains('"') {
                for seg in arm.split('|') {
                    if let Some(v) = extract_quoted_arg(seg) {
                        verbs.push(v.to_string());
                    }
                }
            }
        }
        let opens = line.matches('{').count();
        let closes = line.matches('}').count();
        if opens > 0 {
            entered = true;
        }
        depth = depth.saturating_add(opens).saturating_sub(closes);
        if entered && depth == 0 {
            break;
        }
    }
    assert!(!verbs.is_empty(), "no custom verbs parsed for `{fn_name}`");
    verbs
}

fn fill_concrete_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut rest = path;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let (name, tail) = after.split_once('}').expect("matching brace");
        let sample = match name {
            "vault_id" | "vaultId" => "v1",
            "asset_id" | "assetId" => "native.ethereum-mainnet",
            "network_id" | "networkId" => "ethereum-mainnet",
            "wallet_id" | "walletId" => "w1",
            "address_id" | "addressId" => "a1",
            "tx_id" | "transactionId" => "tx1",
            "req_id" | "transactionRequestId" => "req1",
            _ => "id1",
        };
        out.push_str(sample);
        rest = tail;
    }
    out.push_str(rest);
    out
}

async fn test_router() -> axum::Router {
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let webhooks =
        WebhookDispatcher::new(Some(include_str!("../../utilars/tests/test_key.pem"))).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(chrono::Utc::now()));
    let auth = AuthConfig {
        strict: false,
        public_key_pem: None,
        jwt_audience: DEFAULT_JWT_AUDIENCE.into(),
        jwt_subject: None,
    };
    let engine = Engine::builder(store, webhooks)
        .clock(clock)
        .auth(auth)
        .build();
    utila_mock::api::build_router(engine)
}

async fn dispatch_status(app: &axum::Router, method: &str, path: &str) -> StatusCode {
    let body = if method == "POST" {
        Body::from("{}")
    } else {
        Body::empty()
    };
    let req = Request::builder()
        .method(Method::from_bytes(method.as_bytes()).unwrap())
        .uri(path)
        .header("authorization", "Bearer any")
        .header("content-type", "application/json")
        .body(body)
        .unwrap();
    app.clone().oneshot(req).await.unwrap().status()
}

#[tokio::test]
async fn every_routes_rs_endpoint_matches_openapi_and_dispatches() {
    let spec: OpenApiPaths = serde_json::from_str(OPENAPI_JSON).expect("valid openapi json");
    let mut spec_ops: HashSet<(String, String)> = HashSet::new();
    for (path, item) in &spec.paths {
        for method in item.keys() {
            let m = method.to_ascii_uppercase();
            if matches!(m.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
                spec_ops.insert((m, normalize_params(path)));
            }
        }
    }

    let fns = parse_router_functions(ROUTES_RS);
    let mut routes = Vec::new();
    collect_routes(&fns, "router", "/v2", &mut routes);
    assert!(
        routes.len() >= 25,
        "expected parsed routes from routes.rs, got {}",
        routes.len()
    );

    let app = test_router().await;
    for route in &routes {
        if let Some(handler_fn) = &route.post_action_fn {
            let norm_prefix = normalize_params(&route.path);
            for verb in handled_post_action_verbs(handler_fn) {
                let norm = format!("{norm_prefix}:{verb}");
                assert!(
                    spec_ops.contains(&("POST".into(), norm.clone())),
                    "custom verb `POST {norm}` in `{handler_fn}` does not exist in openapi/utila.v2.json"
                );
                let concrete = format!("{}:{verb}", fill_concrete_path(&route.path));
                let status = dispatch_status(&app, "POST", &concrete).await;
                assert_ne!(status, StatusCode::NOT_IMPLEMENTED, "POST {concrete}");
                assert_ne!(status, StatusCode::METHOD_NOT_ALLOWED, "POST {concrete}");
            }
        } else {
            let norm = normalize_params(&route.path);
            assert!(
                spec_ops.contains(&(route.method.to_string(), norm)),
                "route `{} {}` does not exist in openapi/utila.v2.json",
                route.method,
                route.path
            );
            let concrete = fill_concrete_path(&route.path);
            let status = dispatch_status(&app, route.method, &concrete).await;
            assert_ne!(
                status,
                StatusCode::NOT_IMPLEMENTED,
                "route `{} {concrete}` fell through to 501",
                route.method
            );
            assert_ne!(
                status,
                StatusCode::METHOD_NOT_ALLOWED,
                "route `{} {concrete}` returned 405",
                route.method
            );
        }
    }
}
