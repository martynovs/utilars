//! The `transactions()` group. This module is wiring only: the transaction model lives in
//! [`model`], the `Transactions` accessor in [`api`], the request builders in [`builders`], the
//! `details` oneof and its shared transfer-endpoint / sponsor types in [`details`], the per-kind
//! input structs in the per-chain modules ([`evm`], [`solana`], [`stellar`], [`sui`], [`tron`],
//! [`xrpl`]) plus the chain-agnostic transfer kinds in [`transfer`], and the read-side EVM
//! records in [`evm_record`].

mod api;
mod builders;
mod details;
mod evm;
mod evm_record;
mod model;
mod solana;
mod stellar;
mod sui;
mod transfer;
mod tron;
mod xrpl;

pub use api::Transactions;
pub use builders::{EstimateFeeBuilder, InitiateBuilder, ListTransactionsBuilder, ReplaceBuilder};
pub use details::{Sponsor, TransactionDetails, TransferEndpoint};
pub use evm::{EvmAccountDelegation, EvmPersonalSign, EvmTransaction, EvmTypedData};
pub use evm_record::{EvmAuthorization, EvmGas, EvmSubmission, EvmTransactionDetails};
pub use model::{
    AddressBalanceChange, AmlScreening, BalanceChange, EvmFee, FeeEstimate, Initiated, Priority,
    ReplacementType, Simulation, Transaction, TransactionKind, TransactionPage, TransactionRequest,
    Transfer, TronFee, Vote,
};
pub use solana::SolanaRaw;
pub use stellar::{
    StellarMemo, StellarMemoType, StellarOpBody, StellarOperation, StellarRaw, StellarTimeBounds,
    StellarTransaction, StellarTransactionBuilder,
};
pub use sui::SuiRaw;
pub use transfer::{AssetTransfer, BatchAssetTransfer, BatchDestination, ExchangeWithdrawal};
pub use tron::{
    TronAction, TronContractCall, TronDelegate, TronFreeze, TronResource, TronTransaction,
    TronTransactionBuilder, TronTriggerSmartContract, TronUndelegate, TronVote,
};
pub use xrpl::XrplRaw;
