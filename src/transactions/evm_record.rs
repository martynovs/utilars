//! What the API reports back about EVM transactions: the on-chain gas fields, EIP-7702
//! authorizations, and the gas-abstracted submission grouping sponsored transactions. The input
//! structs for initiating EVM transactions live in [`super::evm`].

use crate::generated::types::{
    Apiv2Address, V2EvmSubmissionDetails, V2EvmTransactionGas, V2TransactionEvmAccountDelegation,
    V2TransactionEvmTransaction, V2TransactionEvmTransactionAuthorization,
};
use crate::resource::{EvmSubmissionRef, ResourceName, TransactionRef};

/// The on-chain EVM details of a [`super::Transaction`].
#[derive(Debug, Clone)]
pub struct EvmTransactionDetails {
    pub from_address: Option<String>,
    pub to_address: Option<String>,
    pub nonce: Option<String>,
    /// The EIP-155 chain id, as a decimal string.
    pub chain_id: Option<String>,
    pub fee: Option<EvmGas>,
    /// The EIP-7702 authorizations carried by the transaction; empty when there are none.
    pub authorizations: Vec<EvmAuthorization>,
}

impl From<V2TransactionEvmTransaction> for EvmTransactionDetails {
    fn from(t: V2TransactionEvmTransaction) -> Self {
        Self {
            from_address: address(t.from_address),
            to_address: address(t.to_address),
            nonce: text(t.nonce),
            chain_id: text(t.chain_id),
            fee: t.fee.map(EvmGas::from),
            authorizations: t
                .authorization_details
                .map(|d| d.authorization_list)
                .unwrap_or_default()
                .into_iter()
                .map(EvmAuthorization::from)
                .collect(),
        }
    }
}

/// The gas fields of an EVM transaction, verbatim as reported (decimal or `0x` hex strings).
///
/// The API documents `gas_price` for legacy (pre-EIP-1559) transactions and the two `max_*`
/// caps for dynamic ones. A cap is an upper bound, not the price paid.
#[derive(Debug, Clone)]
pub struct EvmGas {
    pub gas_limit: Option<String>,
    pub gas_used: Option<String>,
    pub gas_price: Option<String>,
    pub max_fee_per_gas: Option<String>,
    pub max_priority_fee_per_gas: Option<String>,
}

impl From<V2EvmTransactionGas> for EvmGas {
    fn from(g: V2EvmTransactionGas) -> Self {
        Self {
            gas_limit: text(g.gas_limit),
            gas_used: text(g.gas_used),
            gas_price: text(g.gas_price),
            max_fee_per_gas: text(g.max_fee_per_gas),
            max_priority_fee_per_gas: text(g.max_priority_fee_per_gas),
        }
    }
}

/// An EIP-7702 authorization: `signer` delegating its account to `contract_address`.
#[derive(Debug, Clone)]
pub struct EvmAuthorization {
    pub signer: Option<String>,
    pub contract_address: Option<String>,
    pub chain_id: Option<String>,
    pub nonce: Option<String>,
}

impl From<V2TransactionEvmTransactionAuthorization> for EvmAuthorization {
    fn from(a: V2TransactionEvmTransactionAuthorization) -> Self {
        Self {
            signer: address(a.signer),
            contract_address: address(a.contract_address),
            chain_id: text(a.chain_id),
            nonce: text(a.nonce),
        }
    }
}

impl From<V2TransactionEvmAccountDelegation> for EvmAuthorization {
    fn from(d: V2TransactionEvmAccountDelegation) -> Self {
        Self {
            signer: address(d.signer_address),
            contract_address: address(d.contract_address),
            chain_id: text(d.chain_id),
            nonce: text(d.nonce),
        }
    }
}

/// The transactions broadcast together as one gas-abstracted (sponsored) EVM submission.
#[derive(Debug, Clone)]
pub struct EvmSubmission {
    pub name: ResourceName<EvmSubmissionRef>,
    /// The EIP-7702 authorization transactions.
    pub authorization_transactions: Vec<ResourceName<TransactionRef>>,
    /// The user-signed transactions of the bundle (delegations, execute calls).
    pub user_op_transactions: Vec<ResourceName<TransactionRef>>,
    /// The most recent transaction through which the sponsor submits the bundle.
    pub last_submitting_transaction: Option<ResourceName<TransactionRef>>,
}

impl From<V2EvmSubmissionDetails> for EvmSubmission {
    fn from(s: V2EvmSubmissionDetails) -> Self {
        Self {
            name: ResourceName::parse(s.name),
            authorization_transactions: transaction_names(s.authorization_transactions),
            user_op_transactions: transaction_names(s.user_op_transactions),
            last_submitting_transaction: text(s.last_submitting_transaction)
                .map(ResourceName::parse),
        }
    }
}

fn text(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.is_empty())
}

fn address(value: Option<Apiv2Address>) -> Option<String> {
    text(value.and_then(|a| a.value))
}

fn transaction_names(names: Vec<String>) -> Vec<ResourceName<TransactionRef>> {
    names.into_iter().map(ResourceName::parse).collect()
}
