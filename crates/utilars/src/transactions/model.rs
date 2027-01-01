//! Curated response/request model types for the `transactions()` group.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::client::enum_label;
use crate::generated::types::{
    TransactionTransfer, V2AddressBalanceChanges, V2BalanceChange,
    V2EstimateTransactionFeeResponse, V2EvmFeeEstimation, V2ListTransactionsResponse,
    V2Transaction, V2TransactionAmlScreening, V2TransactionPriorityEnum,
    V2TransactionReplacementTypeEnum, V2TransactionRequest, V2TransactionSimulation,
    V2TransactionTypeEnum, V2TronFeeEstimation, V2VoteOnTransactionRequestRequestVote,
};
use crate::resource::{
    AssetId, AssetRef, EvmSubmissionRef, NetworkId, ParseRef, ResourceName, SimulationRef,
    TransactionRef, TransactionRequestRef, UserRef, WalletRef,
};
use crate::webhook_event::TransactionState;

use super::{EvmAuthorization, EvmTransactionDetails};

/// Fee priority.
#[derive(Debug, Clone, Copy)]
pub enum Priority {
    Low,
    Normal,
    High,
}

impl From<Priority> for V2TransactionPriorityEnum {
    fn from(p: Priority) -> Self {
        match p {
            Priority::Low => Self::Low,
            Priority::Normal => Self::Normal,
            Priority::High => Self::High,
        }
    }
}

/// A vote on a pending transaction request.
#[derive(Debug, Clone, Copy)]
pub enum Vote {
    Approve,
    Deny,
}

impl From<Vote> for V2VoteOnTransactionRequestRequestVote {
    fn from(v: Vote) -> Self {
        match v {
            Vote::Approve => Self::Approve,
            Vote::Deny => Self::Deny,
        }
    }
}

/// How a signed transaction should be replaced: cancel it (zero-value self-send) or
/// accelerate it (resubmit with a higher fee).
#[derive(Debug, Clone, Copy)]
pub enum ReplacementType {
    Cancel,
    Accelerate,
}

impl From<ReplacementType> for V2TransactionReplacementTypeEnum {
    fn from(r: ReplacementType) -> Self {
        match r {
            ReplacementType::Cancel => Self::Cancel,
            ReplacementType::Accelerate => Self::Accelerate,
        }
    }
}

/// A transaction as returned by the API (facade subset).
///
/// The common/core fields and the EVM records are curated; the other chain-specific detail
/// unions on `V2Transaction` (`solana_transaction`, `btc_psbt`, …) are intentionally omitted.
#[derive(Debug, Clone)]
pub struct Transaction {
    /// The transaction's resource name (`vaults/{v}/transactions/{t}`), parsed to a
    /// [`TransactionRef`] when it matches that shape.
    pub name: ResourceName<TransactionRef>,
    pub network: Option<NetworkId>,
    pub state: Option<TransactionState>,
    /// The transaction `type`.
    pub kind: Option<TransactionKind>,
    pub sub_type: Option<String>,
    pub direction: Option<String>,
    pub hash: Option<String>,
    /// The block the transaction was mined in (the API sends it as a string; parsed to a number).
    pub block_number: Option<u64>,
    pub note: Option<String>,
    pub spam: bool,
    pub create_time: Option<DateTime<Utc>>,
    pub confirm_time: Option<DateTime<Utc>>,
    pub mine_time: Option<DateTime<Utc>>,
    pub expire_time: Option<DateTime<Utc>>,
    /// The users designated to sign this transaction (`users/{id}` or `users/{email}`).
    pub designated_signers: Vec<ResourceName<UserRef>>,
    pub transfers: Vec<Transfer>,
    pub request: Option<TransactionRequest>,
    /// If this transaction was dropped, the transaction that replaced it.
    pub replacement_transaction: Option<TransactionRef>,
    /// The on-chain details of an EVM transaction.
    pub evm_transaction: Option<EvmTransactionDetails>,
    /// The authorization of an EIP-7702 account delegation.
    pub evm_account_delegation: Option<EvmAuthorization>,
}

impl From<V2Transaction> for Transaction {
    fn from(t: V2Transaction) -> Self {
        Self {
            name: ResourceName::parse(t.name.unwrap_or_default()),
            network: t.network.filter(|s| !s.is_empty()).map(NetworkId::from),
            state: t.state.map(TransactionState::from),
            kind: t.type_.map(TransactionKind::from),
            sub_type: t.sub_type.as_ref().and_then(enum_label),
            direction: t.direction.as_ref().and_then(enum_label),
            hash: t.hash.filter(|s| !s.is_empty()),
            block_number: t.block_number.and_then(|s| s.parse().ok()),
            note: t.note.filter(|s| !s.is_empty()),
            spam: t.spam.unwrap_or(false),
            create_time: t.create_time,
            confirm_time: t.confirm_time,
            mine_time: t.mine_time,
            expire_time: t.expire_time,
            designated_signers: t
                .designated_signers
                .into_iter()
                .map(ResourceName::parse)
                .collect(),
            transfers: t.transfers.into_iter().map(Transfer::from).collect(),
            request: t.request.map(TransactionRequest::from),
            replacement_transaction: t
                .replacement_transaction
                .as_deref()
                .filter(|s| !s.is_empty())
                .and_then(TransactionRef::parse),
            evm_transaction: t.evm_transaction.map(EvmTransactionDetails::from),
            evm_account_delegation: t.evm_account_delegation.map(EvmAuthorization::from),
        }
    }
}

/// What a transaction request represents.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransactionKind {
    /// An on-chain transaction.
    Transaction,
    /// A message to sign (e.g. `personal_sign` / typed data).
    Message,
    /// The API returned the proto unspecified sentinel (type not set).
    Unspecified,
}

impl From<V2TransactionTypeEnum> for TransactionKind {
    fn from(t: V2TransactionTypeEnum) -> Self {
        match t {
            V2TransactionTypeEnum::Transaction => Self::Transaction,
            V2TransactionTypeEnum::Message => Self::Message,
            V2TransactionTypeEnum::EnumUnspecified => Self::Unspecified,
        }
    }
}

/// A single value movement within a transaction.
#[derive(Debug, Clone)]
pub struct Transfer {
    pub asset: Option<AssetId>,
    /// The amount moved, in DISPLAY units (whole tokens).
    pub amount: Option<Decimal>,
    /// The source's plain on-chain address (e.g. `0x…`, `G…`), not a Utila resource name.
    pub source_address: Option<String>,
    /// The destination's plain on-chain address.
    pub destination_address: Option<String>,
    pub note: Option<String>,
}

impl From<TransactionTransfer> for Transfer {
    fn from(t: TransactionTransfer) -> Self {
        Self {
            asset: t
                .asset
                .filter(|s| !s.is_empty())
                .and_then(|s| AssetRef::parse(&s).map(AssetId::from)),
            amount: t.amount.and_then(|s| s.parse::<Decimal>().ok()),
            source_address: t
                .source_address
                .and_then(|a| a.value)
                .filter(|s| !s.is_empty()),
            destination_address: t
                .destination_address
                .and_then(|a| a.value)
                .filter(|s| !s.is_empty()),
            note: t.note.filter(|s| !s.is_empty()),
        }
    }
}

/// The request envelope of a Utila-initiated transaction: who initiated it, the
/// client-supplied external id, and the lifecycle timestamps.
#[derive(Debug, Clone)]
pub struct TransactionRequest {
    pub name: ResourceName<TransactionRequestRef>,
    pub external_id: Option<String>,
    /// The user who initiated the request (`users/{user}`).
    pub initiator: Option<ResourceName<UserRef>>,
    /// The wallet the request was initiated through, if any (`vaults/{v}/wallets/{w}`).
    pub source_wallet: Option<ResourceName<WalletRef>>,
    /// The vault wallet paying the fee of a sponsored transaction.
    pub sponsor_wallet: Option<ResourceName<WalletRef>>,
    /// The gas-abstracted EVM submission this transaction is part of; fetch it with
    /// [`super::Transactions::evm_submission`].
    pub evm_submission: Option<ResourceName<EvmSubmissionRef>>,
    /// A transaction that is blocking this one from being signed.
    pub blocking_transaction: Option<ResourceName<TransactionRef>>,
    pub origin: Option<String>,
    pub approve_time: Option<DateTime<Utc>>,
    pub sign_time: Option<DateTime<Utc>>,
    pub publish_time: Option<DateTime<Utc>>,
    pub cancel_time: Option<DateTime<Utc>>,
    pub expire_time: Option<DateTime<Utc>>,
}

impl From<V2TransactionRequest> for TransactionRequest {
    fn from(r: V2TransactionRequest) -> Self {
        Self {
            name: ResourceName::parse(r.name.unwrap_or_default()),
            external_id: r.external_id.filter(|s| !s.is_empty()),
            initiator: r
                .initiator
                .filter(|s| !s.is_empty())
                .map(ResourceName::parse),
            source_wallet: r
                .source_wallet
                .filter(|s| !s.is_empty())
                .map(ResourceName::parse),
            sponsor_wallet: r
                .sponsor_wallet
                .filter(|s| !s.is_empty())
                .map(ResourceName::parse),
            evm_submission: r
                .evm_submission
                .filter(|s| !s.is_empty())
                .map(ResourceName::parse),
            blocking_transaction: r
                .blocking_transaction
                .filter(|s| !s.is_empty())
                .map(ResourceName::parse),
            origin: r.origin.as_ref().and_then(enum_label),
            approve_time: r.approve_time,
            sign_time: r.sign_time,
            publish_time: r.publish_time,
            cancel_time: r.cancel_time,
            expire_time: r.expire_time,
        }
    }
}

/// The result of AML screening for a transaction (when screening is configured).
#[derive(Debug, Clone)]
pub struct AmlScreening {
    pub provider: Option<String>,
    pub raw_responses: Vec<String>,
}

impl From<V2TransactionAmlScreening> for AmlScreening {
    fn from(a: V2TransactionAmlScreening) -> Self {
        Self {
            provider: a.provider.as_ref().and_then(enum_label),
            raw_responses: a.raw_responses,
        }
    }
}

/// A dry-run of a transaction: the projected per-address balance changes plus any error.
#[derive(Debug, Clone)]
pub struct Simulation {
    pub name: ResourceName<SimulationRef>,
    pub simulation_time: Option<DateTime<Utc>>,
    /// The simulation error message, if the simulation failed.
    pub error: Option<String>,
    pub balance_changes: Vec<AddressBalanceChange>,
}

impl From<V2TransactionSimulation> for Simulation {
    fn from(s: V2TransactionSimulation) -> Self {
        Self {
            name: ResourceName::parse(s.name.unwrap_or_default()),
            simulation_time: s.simulation_time,
            error: s.error.and_then(|e| e.message).filter(|m| !m.is_empty()),
            balance_changes: s
                .address_balance_changes
                .into_iter()
                .map(AddressBalanceChange::from)
                .collect(),
        }
    }
}

/// The projected balance changes at one address from a simulated transaction.
#[derive(Debug, Clone)]
pub struct AddressBalanceChange {
    pub address: Option<String>,
    pub changes: Vec<BalanceChange>,
}

impl From<V2AddressBalanceChanges> for AddressBalanceChange {
    fn from(c: V2AddressBalanceChanges) -> Self {
        Self {
            address: c.address.and_then(|a| a.value).filter(|s| !s.is_empty()),
            changes: c
                .balance_changes
                .into_iter()
                .map(BalanceChange::from)
                .collect(),
        }
    }
}

/// A single asset's projected change at an address.
#[derive(Debug, Clone)]
pub struct BalanceChange {
    pub asset: Option<AssetId>,
    pub amount: Option<String>,
    pub negative: bool,
}

impl From<V2BalanceChange> for BalanceChange {
    fn from(b: V2BalanceChange) -> Self {
        Self {
            asset: b
                .asset
                .filter(|s| !s.is_empty())
                .and_then(|s| AssetRef::parse(&s).map(AssetId::from)),
            amount: b.amount.filter(|s| !s.is_empty()),
            negative: b.negative.unwrap_or(false),
        }
    }
}

/// An estimate of a transaction's fee. `total_fee` is in the network's native units; the
/// chain-specific breakdowns are populated for the relevant family.
#[derive(Debug, Clone)]
pub struct FeeEstimate {
    pub total_fee: Option<String>,
    /// True when the transfer is applied as a gasless transfer (`total_fee` is then `"0"`).
    pub gasless: bool,
    /// The fee converted to fiat, as a decimal. Always USD: the Utila API's only valuation
    /// type is `v2ConvertedValue`, whose `amount` is documented "The amount in USD" and whose
    /// `currencyCode` is documented "Always USD", so the currency is fixed by the upstream
    /// contract and not carried here. (The asset-denomination currency that *can* be non-USD —
    /// e.g. a EUR-denominated TIP-20 token — lives on a different field, `v2AssetTokenInfo`'s
    /// `tip20Currency`, and never flows into a converted value.) `None` when the API
    /// omits/blanks the value or sends a figure that doesn't parse as a decimal.
    pub converted_total_fee: Option<Decimal>,
    pub evm_fee: Option<EvmFee>,
    pub tron_fee: Option<TronFee>,
}

impl From<V2EstimateTransactionFeeResponse> for FeeEstimate {
    fn from(r: V2EstimateTransactionFeeResponse) -> Self {
        Self {
            total_fee: r.total_fee.filter(|s| !s.is_empty()),
            gasless: r.gasless.unwrap_or(false),
            converted_total_fee: r
                .converted_total_fee
                .and_then(|v| v.amount)
                .filter(|s| !s.is_empty())
                .and_then(|s| s.parse::<Decimal>().ok()),
            evm_fee: r.evm_fee.map(EvmFee::from),
            tron_fee: r.tron_fee.map(TronFee::from),
        }
    }
}

/// EVM fee breakdown: gas price (wei) and estimated gas used.
#[derive(Debug, Clone)]
pub struct EvmFee {
    pub gas_price: Option<String>,
    pub gas_used: Option<String>,
}

impl From<V2EvmFeeEstimation> for EvmFee {
    fn from(e: V2EvmFeeEstimation) -> Self {
        Self {
            gas_price: e.gas_price.filter(|s| !s.is_empty()),
            gas_used: e.gas_used.filter(|s| !s.is_empty()),
        }
    }
}

/// Tron fee breakdown (core fields). The per-resource `bandwidth`/`energy` fee objects and
/// the account-activation fee are omitted — only the consumed-resource totals are curated.
#[derive(Debug, Clone)]
pub struct TronFee {
    pub bandwidth_used: Option<String>,
    pub energy_used: Option<String>,
    pub total_sun_used: Option<String>,
}

impl From<V2TronFeeEstimation> for TronFee {
    fn from(t: V2TronFeeEstimation) -> Self {
        Self {
            bandwidth_used: t.bandwidth_used.filter(|s| !s.is_empty()),
            energy_used: t.energy_used.filter(|s| !s.is_empty()),
            total_sun_used: t.total_sun_used.filter(|s| !s.is_empty()),
        }
    }
}

/// The outcome of `initiate`, carrying the (possibly auto-generated) idempotency key.
#[derive(Debug, Clone)]
pub struct Initiated {
    pub request_id: String,
    pub transaction: Option<Transaction>,
}

/// One page of `transactions().list()`.
#[derive(Debug, Clone)]
pub struct TransactionPage {
    pub transactions: Vec<Transaction>,
    pub next_page_token: Option<String>,
    pub total_size: i32,
}

impl From<V2ListTransactionsResponse> for TransactionPage {
    fn from(r: V2ListTransactionsResponse) -> Self {
        Self {
            transactions: r.transactions.into_iter().map(Transaction::from).collect(),
            next_page_token: r.next_page_token.filter(|t| !t.is_empty()),
            total_size: r.total_size.unwrap_or(0),
        }
    }
}
