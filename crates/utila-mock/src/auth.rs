//! Permissive Bearer and opt-in strict RS256 JWT authentication for `/v2/*`.

use std::sync::Arc;

use base64::Engine as _;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;

use crate::config::Clock;

/// Auth configuration for `/v2/*` endpoints.
#[derive(Clone)]
pub struct AuthConfig {
    pub strict: bool,
    pub public_key_pem: Option<String>,
    pub jwt_audience: String,
    pub jwt_subject: Option<String>,
}

/// Verified caller identity extracted from the `Authorization` header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPrincipal {
    pub subject: String,
}

/// Authentication failure mapped to HTTP `401 Unauthorized`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthError(pub String);

#[derive(Debug, Deserialize)]
struct JwtClaims {
    sub: String,
    exp: i64,
}

/// Validate the `Authorization: Bearer <token>` header according to `cfg` and `clock`.
pub fn authenticate(
    auth_header: Option<&str>,
    cfg: &AuthConfig,
    clock: &Arc<dyn Clock>,
) -> Result<AuthPrincipal, AuthError> {
    let header = auth_header
        .map(str::trim)
        .ok_or_else(|| AuthError("missing Authorization header".into()))?;
    let token = header
        .split_once(' ')
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, tok)| tok.trim())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError("expected `Authorization: Bearer <token>`".into()))?;

    if !cfg.strict {
        return Ok(AuthPrincipal {
            subject: permissive_subject_from_token(token),
        });
    }

    let pem = cfg
        .public_key_pem
        .as_deref()
        .ok_or_else(|| AuthError("strict auth enabled but no public key configured".into()))?;
    let decoding_key = DecodingKey::from_rsa_pem(pem.as_bytes())
        .map_err(|e| AuthError(format!("invalid RSA public key: {e}")))?;

    let mut validation = Validation::new(Algorithm::RS256);
    validation.validate_exp = false; // checked explicitly against injectable `clock` below
    validation.set_audience(&[cfg.jwt_audience.as_str()]);

    let data = jsonwebtoken::decode::<JwtClaims>(token, &decoding_key, &validation)
        .map_err(|e| AuthError(format!("invalid JWT: {e}")))?;

    let now_ts = clock.now_utc().timestamp();
    if data.claims.exp <= now_ts {
        return Err(AuthError("JWT expired".into()));
    }
    if let Some(expected_sub) = &cfg.jwt_subject {
        if &data.claims.sub != expected_sub {
            return Err(AuthError(format!(
                "unexpected JWT subject `{}`",
                data.claims.sub
            )));
        }
    }

    Ok(AuthPrincipal {
        subject: data.claims.sub,
    })
}

/// Derive a caller identity in permissive mode so distinct Bearer tokens (e.g. `Bearer alice` vs
/// `Bearer bob`, or distinct unverified JWTs) map to distinct voters for quorum checks.
fn permissive_subject_from_token(token: &str) -> String {
    let mut parts = token.split('.');
    let payload_b64 = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(_), Some(p), Some(_), None) => Some(p),
        _ => None,
    };
    payload_b64
        .and_then(|p| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(p)
                .ok()
        })
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| {
            v.get("sub")
                .and_then(serde_json::Value::as_str)
                .map(ToString::to_string)
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| token.to_string())
}
