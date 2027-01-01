//! SQL repository traits and backend-generic queries (wiring only).

mod control;
mod entities;
mod rows;
mod sql;
mod transactions;
mod tx;

pub(crate) use sql::{Repo, RepoTx, SqlRepo};
