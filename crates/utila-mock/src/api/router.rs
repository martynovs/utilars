//! Axum router, pagination, view parsing, and `/v2/*` auth + HTTP fault middleware.

use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::Router;
use tower_http::trace::TraceLayer;

use crate::api::{control_generated, v2, ApiErr};
use crate::auth;
use crate::engine::Engine;
use crate::faults::{FaultAction, FaultContext};

/// Cursor pagination helper (`pageToken` encodes the numeric offset).
pub fn paginate<T>(
    items: Vec<T>,
    page_size: Option<usize>,
    page_token: Option<&str>,
    skip: Option<usize>,
) -> (Vec<T>, Option<String>) {
    let start = page_token
        .and_then(|t| t.parse::<usize>().ok())
        .unwrap_or(0)
        + skip.unwrap_or(0);
    let size = page_size.filter(|&n| n > 0).unwrap_or(100);
    let total = items.len();
    let page: Vec<T> = items.into_iter().skip(start).take(size).collect();
    let next_offset = start + page.len();
    let next_token = (next_offset < total).then(|| next_offset.to_string());
    (page, next_token)
}

/// `view` query parameter (`BASIC` / `FULL`) defined by Utila v2 wallet & transaction endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResourceView {
    Basic,
    #[default]
    Full,
}

/// Single-field query extractor for endpoints that only take `?view=BASIC|FULL`.
#[derive(Debug, Default, serde::Deserialize)]
pub struct ViewQuery {
    pub view: Option<String>,
}

/// Parse an optional `view` query parameter (`BASIC` or `FULL`), defaulting to `Full`.
pub fn parse_view(raw: Option<&str>) -> Result<ResourceView, ApiErr> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(ResourceView::Full),
        Some(v) if v.eq_ignore_ascii_case("FULL") => Ok(ResourceView::Full),
        Some(v) if v.eq_ignore_ascii_case("BASIC") => Ok(ResourceView::Basic),
        Some(other) => Err(ApiErr::invalid_argument(format!(
            "invalid view `{other}` (expected BASIC or FULL)"
        ))),
    }
}

/// Build the full `axum::Router` combining the TypeSpec-generated `/healthz` + `/_test/*`
/// router and the `/v2/*` Utila API router.
pub fn build_router(engine: Engine) -> Router {
    let v2_routes = v2::router()
        .layer(middleware::from_fn_with_state(
            engine.clone(),
            v2_middleware,
        ))
        .with_state(engine.clone());

    control_generated::mount_control_router(engine)
        .nest("/v2", v2_routes)
        .layer(TraceLayer::new_for_http())
}

async fn v2_middleware(
    State(engine): State<Engine>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    let method = req.method().as_str().to_string();
    let path = format!("/v2{}", req.uri().path());
    let (vault_id, wallet_id) = extract_vault_and_wallet(&path);
    let fctx = FaultContext {
        method: Some(&method),
        path: Some(&path),
        vault_id,
        wallet_id,
        ..FaultContext::default()
    };

    if let Some(FaultAction::Http {
        status,
        code,
        message,
        delay_ms,
    }) = engine
        .faults
        .trigger(&fctx, |a| matches!(a, FaultAction::Http { .. }))
        .await
    {
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        if let Some(st) = status {
            let status_code = StatusCode::from_u16(st).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            return ApiErr {
                status: status_code,
                code: code.unwrap_or_else(|| i32::from(st)),
                message: message.unwrap_or_else(|| "injected HTTP fault".into()),
            }
            .into_response();
        }
    }

    if let Some(FaultAction::AuthReject { message }) = engine
        .faults
        .trigger(&fctx, |a| matches!(a, FaultAction::AuthReject { .. }))
        .await
    {
        return ApiErr::unauthenticated(message.unwrap_or_else(|| "injected auth failure".into()))
            .into_response();
    }

    let auth_header = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok());
    match auth::authenticate(auth_header, &engine.auth, &engine.clock) {
        Ok(principal) => {
            req.extensions_mut().insert(principal);
            next.run(req).await
        }
        Err(e) => ApiErr::unauthenticated(e.0).into_response(),
    }
}

fn extract_vault_and_wallet(path: &str) -> (Option<&str>, Option<&str>) {
    let mut segs = path.split('/').filter(|s| !s.is_empty());
    let mut vault_id = None;
    let mut wallet_id = None;
    while let Some(seg) = segs.next() {
        if seg == "vaults" {
            if let Some(v) = segs.next() {
                vault_id = Some(v.split_once(':').map_or(v, |(id, _)| id));
            }
        } else if seg == "wallets" {
            if let Some(w) = segs.next() {
                let bare = w.split_once(':').map_or(w, |(id, _)| id);
                if bare != "-" {
                    wallet_id = Some(bare);
                }
            }
        }
    }
    (vault_id, wallet_id)
}
