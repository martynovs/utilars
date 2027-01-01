//! HTTP error types (`ApiErr` for Utila v2 `google.rpc.Status` and `ControlErr` for `/_test/*`).

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use utilars::wire::GoogleRpcStatus;

use crate::engine::ledger::LedgerError;
use crate::engine::transactions::TxError;
use crate::filter::FilterError;

/// Unified HTTP error returning Utila's `google.rpc.Status`-shaped JSON envelope.
#[derive(Debug)]
pub struct ApiErr {
    pub status: StatusCode,
    pub code: i32,
    pub message: String,
}

impl ApiErr {
    pub fn invalid_argument(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code: 3,
            message: msg.into(),
        }
    }

    pub fn unauthenticated(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            code: 16,
            message: msg.into(),
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            code: 5,
            message: msg.into(),
        }
    }

    pub fn failed_precondition(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::PRECONDITION_FAILED,
            code: 9,
            message: msg.into(),
        }
    }

    pub fn unimplemented(path: &str) -> Self {
        Self {
            status: StatusCode::NOT_IMPLEMENTED,
            code: 12,
            message: format!("endpoint `{path}` is not implemented in utila-mock v1"),
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: 13,
            message: msg.into(),
        }
    }
}

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(GoogleRpcStatus {
                code: Some(self.code),
                message: Some(self.message),
                details: Vec::new(),
            }),
        )
            .into_response()
    }
}

/// Control-plane error returning `ControlErrorBody { code, message }` generated from `testapi/common.tsp`.
#[derive(Debug)]
pub struct ControlErr(pub ApiErr);

impl IntoResponse for ControlErr {
    fn into_response(self) -> Response {
        let code_str = match self.0.code {
            3 => "INVALID_ARGUMENT",
            5 => "NOT_FOUND",
            9 => "FAILED_PRECONDITION",
            10 => "ABORTED",
            12 => "UNIMPLEMENTED",
            16 => "UNAUTHENTICATED",
            _ => "INTERNAL",
        };
        (
            self.0.status,
            Json(crate::control_api::types::ControlErrorBody {
                code: code_str.into(),
                message: self.0.message,
                details: None,
            }),
        )
            .into_response()
    }
}

impl<T: Into<ApiErr>> From<T> for ControlErr {
    fn from(e: T) -> Self {
        Self(e.into())
    }
}

impl From<anyhow::Error> for ApiErr {
    fn from(e: anyhow::Error) -> Self {
        Self::internal(e.to_string())
    }
}

impl From<FilterError> for ApiErr {
    fn from(e: FilterError) -> Self {
        Self::invalid_argument(e.to_string())
    }
}

impl From<LedgerError> for ApiErr {
    fn from(e: LedgerError) -> Self {
        match e {
            LedgerError::InvalidAmount(_) | LedgerError::InsufficientBalance { .. } => {
                Self::invalid_argument(e.to_string())
            }
            LedgerError::Conflict => Self {
                status: StatusCode::CONFLICT,
                code: 10,
                message: e.to_string(),
            },
            LedgerError::Storage(err) => Self::internal(err.to_string()),
        }
    }
}

impl From<TxError> for ApiErr {
    fn from(e: TxError) -> Self {
        match e {
            TxError::NotFound(m) => Self::not_found(m),
            TxError::InvalidArgument(m) => Self::invalid_argument(m),
            TxError::FailedPrecondition(m) => Self::failed_precondition(m),
            TxError::Ledger(le) => Self::from(le),
            TxError::Internal(err) => Self::internal(err.to_string()),
        }
    }
}
