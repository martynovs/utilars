//! The `transactions()` group accessor: `Transactions<'a>` read/action entry points.
//!
//! Model types live in [`super::model`], request builders in [`super::builders`], and the
//! `details` oneof + per-chain inputs in the remaining sibling modules.

use crate::client::{enum_label, UtilaClient};
use crate::error::{ApiError, Result};
use crate::generated::types::{
    TransactionsGetTransactionView, TransactionsPublishTransactionBody,
    TransactionsVoteOnTransactionRequestBody,
};
use crate::generated::ClientTransactionsExt;
use crate::resource::{EvmSubmissionId, TransactionId, TransactionRef, VaultId};

use super::builders::{
    EstimateFeeBuilder, InitiateBuilder, ListTransactionsBuilder, ReplaceBuilder,
};
use super::details::TransactionDetails;
use super::model::{AmlScreening, ReplacementType, Simulation, Transaction, Vote};
use super::{
    AssetTransfer, BatchAssetTransfer, EvmAccountDelegation, EvmPersonalSign, EvmSubmission,
    EvmTransaction, EvmTypedData, ExchangeWithdrawal, SolanaRaw, StellarRaw, StellarTransaction,
    SuiRaw, TronTransaction, TronTriggerSmartContract, XrplRaw,
};

pub struct Transactions<'a> {
    pub(crate) client: &'a UtilaClient,
}

impl<'a> Transactions<'a> {
    /// Internal entry point: every per-kind `send` method funnels through here, returning the
    /// modifier builder whose terminal `.send().await` issues the request.
    fn initiate(&self, vault: VaultId, details: TransactionDetails) -> InitiateBuilder<'a> {
        InitiateBuilder {
            client: self.client,
            vault,
            details,
            request_id: None,
            priority: None,
            note: None,
            external_id: None,
            validate_only: false,
            run_simulation: false,
            designated_signers: Vec::new(),
        }
    }

    /// Transfer an asset from a wallet to a destination.
    pub fn asset_transfer(&self, vault: VaultId, transfer: AssetTransfer) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::AssetTransfer(transfer))
    }
    /// Transfer one asset to many destinations in a single transaction.
    pub fn batch_asset_transfer(
        &self,
        vault: VaultId,
        transfer: BatchAssetTransfer,
    ) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::BatchAssetTransfer(transfer))
    }
    /// Submit a raw EVM transaction.
    pub fn evm(&self, vault: VaultId, tx: EvmTransaction) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::Evm(tx))
    }
    /// Sign a message with EVM `personal_sign`.
    pub fn evm_personal_sign(&self, vault: VaultId, sign: EvmPersonalSign) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::EvmPersonalSign(sign))
    }
    /// Sign EVM typed data (`eth_signTypedData_v4`).
    pub fn evm_typed_data(&self, vault: VaultId, data: EvmTypedData) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::EvmTypedData(data))
    }
    /// Authorize an EIP-7702 account delegation.
    pub fn evm_account_delegation(
        &self,
        vault: VaultId,
        delegation: EvmAccountDelegation,
    ) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::EvmAccountDelegation(delegation))
    }
    /// Withdraw from a connected exchange account.
    pub fn exchange_withdrawal(
        &self,
        vault: VaultId,
        withdrawal: ExchangeWithdrawal,
    ) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::ExchangeWithdrawal(withdrawal))
    }
    /// Submit a pre-serialized Solana transaction.
    pub fn solana_raw(&self, vault: VaultId, tx: SolanaRaw) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::SolanaRaw(tx))
    }
    /// Submit a structured Stellar transaction (build it via [`StellarTransaction::builder`]).
    pub fn stellar(&self, vault: VaultId, tx: StellarTransaction) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::Stellar(tx))
    }
    /// Submit a pre-built Stellar transaction envelope (XDR).
    pub fn stellar_raw(&self, vault: VaultId, tx: StellarRaw) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::StellarRaw(tx))
    }
    /// Submit a pre-serialized Sui transaction (BCS bytes).
    pub fn sui_raw(&self, vault: VaultId, tx: SuiRaw) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::SuiRaw(tx))
    }
    /// Submit a Tron staking/resource transaction (build it via [`TronTransaction::builder`]).
    pub fn tron(&self, vault: VaultId, tx: TronTransaction) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::Tron(tx))
    }
    /// Call a Tron smart contract directly.
    pub fn tron_trigger_contract(
        &self,
        vault: VaultId,
        call: TronTriggerSmartContract,
    ) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::TronTriggerContract(call))
    }
    /// Submit a raw XRPL transaction (JSON transaction object).
    pub fn xrpl_raw(&self, vault: VaultId, tx: XrplRaw) -> InitiateBuilder<'a> {
        self.initiate(vault, TransactionDetails::XrplRaw(tx))
    }

    /// List a vault's transactions (single page). Returns a builder for the optional
    /// `filter` / `order_by` / pagination; call `.send()` or `.stream()`.
    pub fn list(&self, vault: VaultId) -> ListTransactionsBuilder<'a> {
        ListTransactionsBuilder {
            client: self.client,
            vault,
            filter: None,
            order_by: None,
            page_size: None,
            page_token: None,
        }
    }

    /// Get one transaction by id, in the `FULL` view (which adds fields such as the blocking
    /// transaction).
    pub async fn get(&self, vault: VaultId, transaction: TransactionId) -> Result<Transaction> {
        let resp = self
            .client
            .call(|api| {
                api.transactions_get_transaction()
                    .vault_id(vault.as_str())
                    .transaction_id(transaction.as_str())
                    .view(TransactionsGetTransactionView::Full)
                    .send()
            })
            .await?;
        resp.transaction
            .map(Transaction::from)
            .ok_or_else(|| missing("transaction"))
    }

    /// Get one gas-abstracted EVM submission: the transactions a sponsor broadcasts together.
    pub async fn evm_submission(
        &self,
        vault: VaultId,
        submission: EvmSubmissionId,
    ) -> Result<EvmSubmission> {
        let resp = self
            .client
            .call(|api| {
                api.transactions_get_evm_submission()
                    .vault_id(vault.as_str())
                    .evm_submission_id(submission.as_str())
                    .send()
            })
            .await?;
        resp.evm_submission
            .map(EvmSubmission::from)
            .ok_or_else(|| missing("evm_submission"))
    }

    /// Get several transactions in a vault by id.
    pub async fn batch_get(
        &self,
        vault: VaultId,
        transactions: &[TransactionId],
    ) -> Result<Vec<Transaction>> {
        let names: Vec<String> = transactions
            .iter()
            .map(|t| TransactionRef::resource_name(&vault, t))
            .collect();
        let resp = self
            .client
            .call(|api| {
                api.transactions_batch_get_transactions()
                    .vault_id(vault.as_str())
                    .names(names)
                    .send()
            })
            .await?;
        Ok(resp
            .transactions
            .into_iter()
            .map(Transaction::from)
            .collect())
    }

    /// Cancel a transaction before it is signed (initiator or admin only). For an
    /// already-signed transaction use [`Self::replace`] instead.
    pub async fn cancel(&self, vault: VaultId, transaction: TransactionId) -> Result<()> {
        self.client
            .call(|api| {
                api.transactions_cancel_transaction()
                    .vault_id(vault.as_str())
                    .transaction_id(transaction.as_str())
                    .send()
            })
            .await?;
        Ok(())
    }

    /// Manually publish a fully-signed transaction to the blockchain (EVM only, currently).
    pub async fn publish(&self, vault: VaultId, transaction: TransactionId) -> Result<Transaction> {
        let resp = self
            .client
            .call(|api| {
                api.transactions_publish_transaction()
                    .vault_id(vault.as_str())
                    .transaction_id(transaction.as_str())
                    .body(TransactionsPublishTransactionBody(serde_json::Map::new()))
                    .send()
            })
            .await?;
        resp.transaction
            .map(Transaction::from)
            .ok_or_else(|| missing("transaction"))
    }

    /// Replace a signed-but-unmined transaction (cancel or accelerate). Returns a builder
    /// for the optional note / designated signers; call `.send().await`.
    pub fn replace(
        &self,
        vault: VaultId,
        transaction: TransactionId,
        replacement: ReplacementType,
    ) -> ReplaceBuilder<'a> {
        ReplaceBuilder {
            client: self.client,
            vault,
            transaction,
            replacement,
            note: None,
            designated_signers: Vec::new(),
        }
    }

    /// Vote on a pending transaction request. Returns the resulting transaction state, if
    /// the server reported one.
    pub async fn vote(
        &self,
        vault: VaultId,
        request_id: impl Into<String>,
        vote: Vote,
    ) -> Result<Option<String>> {
        let request_id = request_id.into();
        let body = TransactionsVoteOnTransactionRequestBody { vote: vote.into() };
        let resp = self
            .client
            .call(|api| {
                api.transactions_vote_on_transaction_request()
                    .vault_id(vault.as_str())
                    .transaction_request_id(request_id)
                    .body(body)
                    .send()
            })
            .await?;
        Ok(resp.transaction_state.as_ref().and_then(enum_label))
    }

    /// The latest simulation for a transaction.
    pub async fn latest_simulation(
        &self,
        vault: VaultId,
        transaction: TransactionId,
    ) -> Result<Simulation> {
        let resp = self
            .client
            .call(|api| {
                api.transactions_get_latest_transaction_simulation()
                    .vault_id(vault.as_str())
                    .transaction_id(transaction.as_str())
                    .send()
            })
            .await?;
        resp.transaction_simulation
            .map(Simulation::from)
            .ok_or_else(|| missing("transaction_simulation"))
    }

    /// The AML screening result for a transaction (where screening is configured).
    pub async fn aml_screening(
        &self,
        vault: VaultId,
        transaction: TransactionId,
    ) -> Result<AmlScreening> {
        let resp = self
            .client
            .call(|api| {
                api.transactions_get_transaction_aml_screening()
                    .vault_id(vault.as_str())
                    .transaction_id(transaction.as_str())
                    .send()
            })
            .await?;
        resp.aml_screening
            .map(AmlScreening::from)
            .ok_or_else(|| missing("aml_screening"))
    }

    /// Estimate the fee for a prospective transaction. Returns a builder for the optional
    /// priority; call `.send().await`.
    pub fn estimate_fee(
        &self,
        vault: VaultId,
        details: TransactionDetails,
    ) -> EstimateFeeBuilder<'a> {
        EstimateFeeBuilder {
            client: self.client,
            vault,
            details,
            priority: None,
        }
    }
}

/// A missing top-level response field surfaces as a synthetic API error.
pub(super) fn missing(field: &str) -> ApiError {
    ApiError::missing(field)
}

#[cfg(test)]
mod tests {
    use super::super::model::{Priority, TransactionKind};
    use super::*;
    use crate::generated::types::{V2TransactionPriorityEnum as E, V2TransactionTypeEnum};
    use crate::resource::{AssetId, NetworkId};
    use crate::TransferEndpoint;

    #[test]
    fn priority_maps_every_variant() {
        assert!(matches!(E::from(Priority::Low), E::Low));
        assert!(matches!(E::from(Priority::Normal), E::Normal));
        assert!(matches!(E::from(Priority::High), E::High));
    }

    #[test]
    fn transaction_kind_maps_both_variants() {
        assert_eq!(
            TransactionKind::from(V2TransactionTypeEnum::Transaction),
            TransactionKind::Transaction
        );
        assert_eq!(
            TransactionKind::from(V2TransactionTypeEnum::Message),
            TransactionKind::Message
        );
        assert_eq!(
            TransactionKind::from(V2TransactionTypeEnum::EnumUnspecified),
            TransactionKind::Unspecified
        );
    }

    #[test]
    fn vote_and_replacement_map_every_variant() {
        use crate::generated::types::{
            V2TransactionReplacementTypeEnum as R, V2VoteOnTransactionRequestRequestVote as V,
        };
        assert!(matches!(V::from(Vote::Approve), V::Approve));
        assert!(matches!(V::from(Vote::Deny), V::Deny));
        assert!(matches!(R::from(ReplacementType::Cancel), R::Cancel));
        assert!(matches!(
            R::from(ReplacementType::Accelerate),
            R::Accelerate
        ));
    }

    fn test_client() -> UtilaClient {
        UtilaClient::builder()
            .credential(
                "a",
                crate::auth::SignerSource::local_pem(include_bytes!("../../tests/test_key.pem"))
                    .unwrap(),
            )
            .base_url("http://localhost")
            .build()
            .unwrap()
    }

    /// Every per-kind entry method funnels the right [`TransactionDetails`] variant into the
    /// returned builder (without issuing a request).
    #[test]
    fn per_kind_transfer_and_evm_methods_select_the_right_variant() {
        use rust_decimal::dec;
        let c = test_client();
        let v = || VaultId::new("vault");
        let txs = c.transactions();

        assert!(matches!(
            txs.asset_transfer(
                v(),
                AssetTransfer {
                    asset: AssetId::from_static("x"),
                    source: TransferEndpoint::address("s"),
                    destination: TransferEndpoint::address("d"),
                    amount: dec!(1),
                    memo: None,
                    sponsor: None,
                    pay_fee_from_amount: None,
                    stellar_memo: None,
                    xrpl_destination_tag: None,
                }
            )
            .details,
            TransactionDetails::AssetTransfer(_)
        ));
        assert!(matches!(
            txs.batch_asset_transfer(
                v(),
                BatchAssetTransfer {
                    asset: AssetId::from_static("x"),
                    source: TransferEndpoint::address("s"),
                    destinations: vec![],
                }
            )
            .details,
            TransactionDetails::BatchAssetTransfer(_)
        ));
        assert!(matches!(
            txs.evm(
                v(),
                EvmTransaction {
                    from_address: "0xa".into(),
                    network: NetworkId::ETHEREUM_MAINNET,
                    to: None,
                    value: None,
                    data: None,
                    publish: None,
                }
            )
            .details,
            TransactionDetails::Evm(_)
        ));
        assert!(matches!(
            txs.evm_personal_sign(
                v(),
                EvmPersonalSign {
                    from_address: "0xa".into(),
                    message: None,
                    message_hex: None,
                }
            )
            .details,
            TransactionDetails::EvmPersonalSign(_)
        ));
        assert!(matches!(
            txs.evm_typed_data(
                v(),
                EvmTypedData {
                    from_address: "0xa".into(),
                    message: "{}".into(),
                }
            )
            .details,
            TransactionDetails::EvmTypedData(_)
        ));
        assert!(matches!(
            txs.evm_account_delegation(
                v(),
                EvmAccountDelegation {
                    from_address: "0xa".into(),
                    contract_address: "0xc".into(),
                    chain_id: None,
                    nonce: None,
                    offset_nonce: None,
                }
            )
            .details,
            TransactionDetails::EvmAccountDelegation(_)
        ));
    }

    #[test]
    fn per_kind_non_evm_methods_select_the_right_variant() {
        use rust_decimal::dec;
        let c = test_client();
        let v = || VaultId::new("vault");
        let txs = c.transactions();

        assert!(matches!(
            txs.exchange_withdrawal(
                v(),
                ExchangeWithdrawal {
                    asset: AssetId::from_static("x"),
                    amount: dec!(1),
                    source: "s".into(),
                    destination: "d".into(),
                    destination_network: "n".into(),
                    pay_fee_from_amount: None,
                }
            )
            .details,
            TransactionDetails::ExchangeWithdrawal(_)
        ));
        assert!(matches!(
            txs.solana_raw(
                v(),
                SolanaRaw {
                    network: NetworkId::SOLANA_MAINNET,
                    raw_transaction: "x".into(),
                    publish: None,
                    replace_blockhash: None,
                    try_replace_blockhash: None,
                }
            )
            .details,
            TransactionDetails::SolanaRaw(_)
        ));
        assert!(matches!(
            txs.stellar(
                v(),
                StellarTransaction::builder()
                    .network("stellar-mainnet")
                    .source_address("G")
                    .build()
                    .unwrap()
            )
            .details,
            TransactionDetails::Stellar(_)
        ));
        assert!(matches!(
            txs.stellar_raw(
                v(),
                StellarRaw {
                    network: NetworkId::STELLAR_MAINNET,
                    source_address: "G".into(),
                    xdr_envelope: "AAAA".into(),
                    publish: None,
                    use_latest_sequence_number: None,
                }
            )
            .details,
            TransactionDetails::StellarRaw(_)
        ));
        assert!(matches!(
            txs.sui_raw(
                v(),
                SuiRaw {
                    network: NetworkId::SUI_MAINNET,
                    sender: "0xs".into(),
                    tx_bcs_bytes: "AAAA".into(),
                    publish: None,
                }
            )
            .details,
            TransactionDetails::SuiRaw(_)
        ));
    }

    #[test]
    fn per_kind_tron_and_xrpl_methods_select_the_right_variant() {
        let c = test_client();
        let v = || VaultId::new("vault");
        let txs = c.transactions();

        assert!(matches!(
            txs.tron(
                v(),
                TronTransaction::builder()
                    .network("tron-mainnet")
                    .action(crate::transactions::TronAction::WithdrawBalance {
                        owner_address: "T".into(),
                    })
                    .build()
                    .unwrap()
            )
            .details,
            TransactionDetails::Tron(_)
        ));
        assert!(matches!(
            txs.tron_trigger_contract(
                v(),
                TronTriggerSmartContract {
                    network: NetworkId::TRON_MAINNET,
                    owner_address: "T".into(),
                    contract_address: "Tc".into(),
                    data: None,
                    call_value: None,
                }
            )
            .details,
            TransactionDetails::TronTriggerContract(_)
        ));
        assert!(matches!(
            txs.xrpl_raw(
                v(),
                XrplRaw {
                    network: NetworkId::XRPL_MAINNET,
                    sender: "r".into(),
                    json_transaction_data: serde_json::Map::new(),
                    publish: None,
                }
            )
            .details,
            TransactionDetails::XrplRaw(_)
        ));
    }
}
