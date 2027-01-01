//! HTTP API layer (wiring only).

pub mod control;
pub mod control_generated;
mod error;
mod router;
pub mod v2;

pub use error::{ApiErr, ControlErr};
pub use router::{build_router, paginate, parse_view, ResourceView, ViewQuery};
