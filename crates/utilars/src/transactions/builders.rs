//! Request builders and pagination streaming for the `transactions()` group.

use futures::stream::{self, Stream, TryStreamExt};
use uuid::Uuid;

use crate::client::UtilaClient;
use crate::error::{ApiError, Result};
use crate::generated::types::{
    TransactionsEstimateTransactionFeeBody, TransactionsInitiateTransactionBody,
    TransactionsReplaceTransactionBody, V2ListTransactionsResponse,
};
use crate::generated::ClientTransactionsExt;
use crate::resource::{TransactionId, UserRef, VaultId};

use super::api::missing;
use super::details::{map_details, map_estimate_details, TransactionDetails};
use super::model::{
    FeeEstimate, Initiated, Priority, ReplacementType, Transaction, TransactionPage,
};

pub struct InitiateBuilder<'a> {
    pub(super) client: &'a UtilaClient,
    pub(super) vault: VaultId,
    pub(super) details: TransactionDetails,
    pub(super) request_id: Option<String>,
    pub(super) priority: Option<Priority>,
    pub(super) note: Option<String>,
    pub(super) external_id: Option<String>,
    pub(super) validate_only: bool,
    pub(super) run_simulation: bool,
    pub(super) designated_signers: Vec<UserRef>,
}

impl InitiateBuilder<'_> {
    /// Override the idempotency key (default: a fresh UUID). Reuse it to retry safely.
    pub fn request_id(mut self, id: impl Into<String>) -> Self {
        self.request_id = Some(id.into());
        self
    }
    pub fn priority(mut self, p: Priority) -> Self {
        self.priority = Some(p);
        self
    }
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }
    pub fn external_id(mut self, id: impl Into<String>) -> Self {
        self.external_id = Some(id.into());
        self
    }
    pub fn validate_only(mut self, v: bool) -> Self {
        self.validate_only = v;
        self
    }
    pub fn run_simulation(mut self, v: bool) -> Self {
        self.run_simulation = v;
        self
    }
    /// Designate specific signers (build each with [`UserRef::new`], from a user id or email).
    /// An empty list (the default) leaves `designatedSigners` out of the request.
    ///
    /// Needed when a co-signer must approve every signature a request produces — e.g. a
    /// sponsored transfer also creates an EIP-7702 delegation, which the vault policy assigns
    /// to no one unless the signer is designated here.
    pub fn designated_signers(mut self, signers: Vec<UserRef>) -> Self {
        self.designated_signers = signers;
        self
    }

    pub async fn send(self) -> Result<Initiated> {
        let request_id = self
            .request_id
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let body = TransactionsInitiateTransactionBody {
            details: map_details(self.details),
            priority: self.priority.map(Into::into),
            note: self.note,
            external_id: self.external_id,
            request_id: Some(request_id.clone()),
            // Only send the boolean modifiers when set (matches the server's omit-default
            // convention and keeps the request body minimal).
            validate_only: self.validate_only.then_some(true),
            run_simulation: self.run_simulation.then_some(true),
            designated_signers: self
                .designated_signers
                .iter()
                .map(ToString::to_string)
                .collect(),
            annotations: std::collections::HashMap::new(),
            skip_initiator_approval: None,
            expire_time: None,
            include_referenced_resources: None,
        };
        let resp = self
            .client
            .call(|api| {
                api.transactions_initiate_transaction()
                    .vault_id(self.vault.as_str())
                    .body(body)
                    .send()
            })
            .await?;
        Ok(Initiated {
            request_id,
            transaction: resp.transaction.map(Transaction::from),
        })
    }
}

pub struct ListTransactionsBuilder<'a> {
    pub(super) client: &'a UtilaClient,
    pub(super) vault: VaultId,
    pub(super) filter: Option<String>,
    pub(super) order_by: Option<String>,
    pub(super) page_size: Option<u32>,
    pub(super) page_token: Option<String>,
}

impl<'a> ListTransactionsBuilder<'a> {
    /// A server-side filter expression (see the Utila filtering docs).
    pub fn filter(mut self, f: impl Into<String>) -> Self {
        self.filter = Some(f.into());
        self
    }
    pub fn order_by(mut self, o: impl Into<String>) -> Self {
        self.order_by = Some(o.into());
        self
    }
    pub fn page_size(mut self, n: u32) -> Self {
        self.page_size = Some(n);
        self
    }
    pub fn page_token(mut self, t: impl Into<String>) -> Self {
        self.page_token = Some(t.into());
        self
    }

    pub async fn send(self) -> Result<TransactionPage> {
        fetch_transactions(
            self.client,
            &self.vault,
            self.filter.as_deref(),
            self.order_by.as_deref(),
            self.page_token.as_deref(),
            self.page_size,
        )
        .await
    }

    /// Stream every transaction across all pages, honoring `filter`/`order_by` and starting
    /// from `page_token` if set.
    pub fn stream(self) -> impl Stream<Item = Result<Transaction>> + 'a {
        transaction_stream(
            self.client,
            self.vault,
            self.filter,
            self.order_by,
            self.page_size,
            self.page_token,
        )
    }
}

pub struct ReplaceBuilder<'a> {
    pub(super) client: &'a UtilaClient,
    pub(super) vault: VaultId,
    pub(super) transaction: TransactionId,
    pub(super) replacement: ReplacementType,
    pub(super) note: Option<String>,
    pub(super) designated_signers: Vec<UserRef>,
}

impl ReplaceBuilder<'_> {
    /// A note for the replacement transaction (visible to all vault members).
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }
    /// Designate specific signers (build each with [`UserRef::new`], from a user id or email).
    pub fn designated_signers(mut self, signers: Vec<UserRef>) -> Self {
        self.designated_signers = signers;
        self
    }

    pub async fn send(self) -> Result<Transaction> {
        let ReplaceBuilder {
            client,
            vault,
            transaction,
            replacement,
            note,
            designated_signers,
        } = self;
        let body = TransactionsReplaceTransactionBody {
            designated_signers: designated_signers.iter().map(ToString::to_string).collect(),
            expire_time: None,
            include_referenced_resources: None,
            note,
            type_: replacement.into(),
        };
        let resp = client
            .call(|api| {
                api.transactions_replace_transaction()
                    .vault_id(vault.as_str())
                    .transaction_id(transaction.as_str())
                    .body(body)
                    .send()
            })
            .await?;
        resp.transaction
            .map(Transaction::from)
            .ok_or_else(|| missing("transaction"))
    }
}

pub struct EstimateFeeBuilder<'a> {
    pub(super) client: &'a UtilaClient,
    pub(super) vault: VaultId,
    pub(super) details: TransactionDetails,
    pub(super) priority: Option<Priority>,
}

impl EstimateFeeBuilder<'_> {
    pub fn priority(mut self, p: Priority) -> Self {
        self.priority = Some(p);
        self
    }

    pub async fn send(self) -> Result<FeeEstimate> {
        let EstimateFeeBuilder {
            client,
            vault,
            details,
            priority,
        } = self;
        let body = TransactionsEstimateTransactionFeeBody {
            details: map_estimate_details(details),
            priority: priority.map(Into::into),
        };
        let resp = client
            .call(|api| {
                api.transactions_estimate_transaction_fee()
                    .vault_id(vault.as_str())
                    .body(body)
                    .send()
            })
            .await?;
        Ok(FeeEstimate::from(resp))
    }
}

enum PageState {
    First,
    Next(String),
    Done,
}

fn transaction_stream(
    client: &UtilaClient,
    vault: VaultId,
    filter: Option<String>,
    order_by: Option<String>,
    page_size: Option<u32>,
    first_token: Option<String>,
) -> impl Stream<Item = Result<Transaction>> + '_ {
    let init = match first_token {
        Some(t) => PageState::Next(t),
        None => PageState::First,
    };
    stream::try_unfold(init, move |state| {
        let vault = vault.clone();
        let filter = filter.clone();
        let order_by = order_by.clone();
        async move {
            let token = match state {
                PageState::First => None,
                PageState::Next(t) => Some(t),
                PageState::Done => return Ok::<_, ApiError>(None),
            };
            let page = fetch_transactions(
                client,
                &vault,
                filter.as_deref(),
                order_by.as_deref(),
                token.as_deref(),
                page_size,
            )
            .await?;
            let next = match page.next_page_token {
                Some(t) => PageState::Next(t),
                None => PageState::Done,
            };
            let items = stream::iter(
                page.transactions
                    .into_iter()
                    .map(Ok::<Transaction, ApiError>),
            );
            Ok(Some((items, next)))
        }
    })
    .try_flatten()
}

async fn fetch_transactions(
    client: &UtilaClient,
    vault: &VaultId,
    filter: Option<&str>,
    order_by: Option<&str>,
    page_token: Option<&str>,
    page_size: Option<u32>,
) -> Result<TransactionPage> {
    let resp: V2ListTransactionsResponse = client
        .call(|api| {
            let mut b = api
                .transactions_list_transactions()
                .vault_id(vault.as_str());
            if let Some(f) = filter {
                b = b.filter(f);
            }
            if let Some(o) = order_by {
                b = b.order_by(o);
            }
            if let Some(n) = page_size {
                b = b.page_size(n);
            }
            if let Some(t) = page_token {
                b = b.page_token(t);
            }
            b.send()
        })
        .await?;
    Ok(resp.into())
}
