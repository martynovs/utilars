//! Stateful transaction lifecycle engine (`auto`/`manual`, quorum, policy, AML, deposits).

use std::time::Duration;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;
use utilars::wire::{
    TransactionsInitiateTransactionBody, V2TransactionStateEnum,
    V2VoteOnTransactionRequestRequestVote,
};
use uuid::Uuid;

use crate::config::{AmlAction, RuntimeConfig, TxMode};
use crate::db::address::generate_tx_hash;
use crate::db::catalog::bare_asset_id;
use crate::db::{DbTx, TransactionRow};
use crate::engine::ledger::{
    credit_destination_tx, mutate_external_balance_tx, parse_decimal, release_reservation_tx,
    reserve_balance_tx, settle_outgoing_confirmed_tx, with_occ_retry, BalanceMutationMode,
    LedgerError,
};
pub use crate::engine::tx_parser::is_terminal_state;
use crate::engine::tx_parser::{
    enum_to_wire, is_terminal_failure, is_tx_conflict, parse_initiate_details,
};
use crate::engine::Engine;
use crate::faults::{FaultAction, FaultContext};

/// Domain errors returned by the transaction engine.
#[derive(Debug, Error)]
pub enum TxError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("failed precondition: {0}")]
    FailedPrecondition(String),
    #[error(transparent)]
    Ledger(#[from] LedgerError),
    #[error("internal error: {0}")]
    Internal(#[from] anyhow::Error),
}

/// Precondition evaluated atomically inside `transition_transaction_guarded`'s OCC SQL transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionGuard {
    /// Allow transition from any state (used by `/_test/.../transition` and engine-internal steps).
    Any,
    /// Reject transitions out of terminal states (used by v2 `:cancel`, `:publish`, `:replace`).
    NonTerminal,
    /// Require the transaction to still be `AWAITING_APPROVAL` (used by v2 `:vote`).
    AwaitingApproval,
}

/// Request payload for `POST /_test/external/transfer`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalTransferRequest {
    pub from_address: String,
    pub to_address: String,
    pub asset: utilars::AssetId,
    pub amount: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_state: Option<V2TransactionStateEnum>,
}

/// Response payload for `POST /_test/external/transfer`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalTransferResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transaction_name: Option<String>,
    pub state: V2TransactionStateEnum,
    pub tx_hash: String,
}

impl Engine {
    /// Initiate a new transaction in `vault_id` (handling idempotency, balance reservation, policy,
    /// AML, domain faults, and `auto`/`manual` progression).
    pub async fn initiate_transaction(
        &self,
        vault_id: &str,
        request_id: Option<&str>,
        req: &TransactionsInitiateTransactionBody,
        caller: &str,
    ) -> Result<TransactionRow, TxError> {
        if self.store.get_vault(vault_id).await?.is_none() {
            return Err(TxError::NotFound(format!("vault `{vault_id}`")));
        }

        let cfg = self.effective_config(vault_id).await?;
        let parsed = parse_initiate_details(vault_id, req, &self.store).await?;
        if let Some(wid) = &parsed.source_wallet_id {
            if let Some(w) = self.store.get_wallet(vault_id, wid).await? {
                if w.external {
                    return Err(TxError::FailedPrecondition(format!(
                        "cannot initiate transaction from external watch-only wallet `{wid}`"
                    )));
                }
            }
        }

        let total: Decimal = parsed.destinations.iter().map(|(_, a)| *a).sum();
        let (row, created_new) = with_occ_retry(
            || {
                self.create_outgoing_tx_record(
                    vault_id,
                    request_id,
                    req,
                    caller,
                    &parsed,
                    cfg.no_balance_check,
                )
            },
            is_tx_conflict,
        )
        .await?;

        if !created_new {
            return Ok(row);
        }
        let tx_name = utilars::TransactionRef::resource_name(&row.vault_id, &row.id);
        self.webhooks
            .emit(
                vault_id,
                "TRANSACTION_CREATED",
                "TRANSACTION",
                &tx_name,
                None,
                &self.faults,
                &self.clock,
            )
            .await;

        self.progress_after_create(row, &cfg, total).await
    }

    async fn create_outgoing_tx_record(
        &self,
        vault_id: &str,
        request_id: Option<&str>,
        req: &TransactionsInitiateTransactionBody,
        caller: &str,
        parsed: &crate::engine::tx_parser::ParsedDetails,
        no_balance_check: bool,
    ) -> Result<(TransactionRow, bool), TxError> {
        let total: Decimal = parsed.destinations.iter().map(|(_, a)| *a).sum();
        let mut db_tx = self.store.begin().await?;
        let now = self.clock.now_utc();
        let tx_id = Uuid::new_v4().simple().to_string();

        if let Some(rid) = request_id.filter(|s| !s.is_empty()) {
            if !self
                .store
                .claim_idempotency_tx(&mut db_tx, vault_id, rid, &tx_id, now)
                .await?
            {
                db_tx.rollback().await?;
                if let Some(existing_id) = self.store.get_idempotency(vault_id, rid).await? {
                    if let Some(tx) = self.store.get_transaction(vault_id, &existing_id).await? {
                        return Ok((tx, false));
                    }
                }
                return Err(TxError::Ledger(LedgerError::Conflict));
            }
        }

        let mut reserved = false;
        if total > Decimal::ZERO {
            if let (Some(wid), Some(aid)) = (&parsed.source_wallet_id, &parsed.asset_id) {
                reserve_balance_tx(
                    &self.store,
                    &mut db_tx,
                    vault_id,
                    wid,
                    &parsed.source_address_id,
                    aid,
                    total,
                    no_balance_check,
                )
                .await?;
                reserved = true;
            }
        }

        let destinations = parsed
            .destinations
            .iter()
            .map(|(d, a)| (d.clone(), a.normalize().to_string()))
            .collect();
        let row = TransactionRow {
            vault_id: vault_id.into(),
            id: tx_id.into(),
            request_id: request_id.map(ToString::to_string),
            external_id: req.external_id.clone(),
            direction: "OUTGOING".into(),
            state: "AWAITING_APPROVAL".into(),
            sub_type: parsed.sub_type.clone(),
            network: parsed.network.clone(),
            asset_id: parsed.asset_id.as_deref().map(Into::into),
            source_wallet_id: parsed.source_wallet_id.as_deref().map(Into::into),
            source_address_id: parsed.source_address_id.as_str().into(),
            from_wallet: parsed.source_wallet_id.as_ref().map(|w| {
                utilars::WalletRef::resource_name(
                    &utilars::VaultId::new(vault_id),
                    &utilars::WalletId::new(w),
                )
            }),
            to_wallet: parsed.to_wallet.clone(),
            from_address: parsed.from_address.clone(),
            to_address: parsed.destinations.first().map(|(d, _)| d.clone()),
            sponsor: parsed.sponsor.clone(),
            tx_hash: None,
            block_number: None,
            spam: false,
            note: req.note.clone(),
            error_message: None,
            pending_approver: Some(caller.into()),
            reserved,
            settled: false,
            destinations,
            created_at: now,
            updated_at: now,
            version: 1,
        };
        self.store.insert_transaction_tx(&mut db_tx, &row).await?;
        db_tx.commit().await?;
        Ok((row, true))
    }

    async fn progress_after_create(
        &self,
        row: TransactionRow,
        cfg: &RuntimeConfig,
        total: Decimal,
    ) -> Result<TransactionRow, TxError> {
        let all_dests: Vec<&str> = if row.destinations.is_empty() {
            row.to_address.as_deref().into_iter().collect()
        } else {
            row.destinations.iter().map(|(d, _)| d.as_str()).collect()
        };

        if let Some(updated) = self.apply_tx_domain_faults(&row, &all_dests).await? {
            return Ok(updated);
        }
        if let Some(updated) = self
            .apply_aml_and_policy(&row, &all_dests, cfg, total)
            .await?
        {
            return Ok(updated);
        }

        match cfg.tx_mode {
            TxMode::Manual => {
                if cfg.pause_at_state == V2TransactionStateEnum::AwaitingApproval {
                    Ok(row)
                } else {
                    self.transition_transaction(
                        &row.vault_id,
                        &row.id,
                        cfg.pause_at_state,
                        None,
                        None,
                        None,
                    )
                    .await
                }
            }
            TxMode::Auto => self.auto_confirm_steps(row, cfg.tx_delay_ms).await,
        }
    }

    async fn apply_tx_domain_faults(
        &self,
        row: &TransactionRow,
        all_dests: &[&str],
    ) -> Result<Option<TransactionRow>, TxError> {
        let wallet_id = row
            .from_wallet
            .as_deref()
            .and_then(|s| s.rsplit('/').next());
        let dest_iter: Vec<Option<&str>> = if all_dests.is_empty() {
            vec![None]
        } else {
            all_dests.iter().copied().map(Some).collect()
        };
        for dest in &dest_iter {
            let fctx = FaultContext {
                vault_id: Some(&row.vault_id),
                wallet_id,
                asset: row.asset_id.as_deref(),
                destination_address: *dest,
                ..FaultContext::default()
            };
            if let Some(FaultAction::TxOutcome { state, error }) = self
                .faults
                .trigger(&fctx, |a| matches!(a, FaultAction::TxOutcome { .. }))
                .await
            {
                return Ok(Some(
                    self.transition_transaction(&row.vault_id, &row.id, state, None, None, error)
                        .await?,
                ));
            }
            if let Some(FaultAction::TxStall { at_state }) = self
                .faults
                .trigger(&fctx, |a| matches!(a, FaultAction::TxStall { .. }))
                .await
            {
                return Ok(Some(
                    self.transition_transaction(&row.vault_id, &row.id, at_state, None, None, None)
                        .await?,
                ));
            }
        }
        Ok(None)
    }

    async fn apply_aml_and_policy(
        &self,
        row: &TransactionRow,
        all_dests: &[&str],
        cfg: &RuntimeConfig,
        total: Decimal,
    ) -> Result<Option<TransactionRow>, TxError> {
        let blocked = all_dests.iter().any(|dest| {
            cfg.aml_rules
                .blocked_addresses
                .iter()
                .any(|b| b.eq_ignore_ascii_case(dest))
        });
        if blocked {
            let action_str = match cfg.aml_rules.action {
                AmlAction::Deny => "DENY",
                AmlAction::Allow => "ALLOW",
                AmlAction::Alert => "ALERT",
            };
            self.webhooks
                .emit(
                    &row.vault_id,
                    "TRANSACTION_AML_SCREENING_RESULT_READY",
                    "TRANSACTION",
                    &utilars::TransactionRef::resource_name(&row.vault_id, &row.id),
                    Some(json!({
                        "transactionAmlScreeningResultReady": { "action": action_str }
                    })),
                    &self.faults,
                    &self.clock,
                )
                .await;
            if cfg.aml_rules.action == AmlAction::Deny {
                return Ok(Some(
                    self.transition_transaction(
                        &row.vault_id,
                        &row.id,
                        V2TransactionStateEnum::DeclinedByAmlPolicy,
                        None,
                        None,
                        Some("declined by AML policy".into()),
                    )
                    .await?,
                ));
            }
        }

        if let Some(thresh) = &cfg.auto_decline_above {
            let same_asset = row
                .asset_id
                .as_deref()
                .is_some_and(|a| bare_asset_id(a) == bare_asset_id(&thresh.asset));
            if same_asset && total > parse_decimal(&thresh.amount).unwrap_or(Decimal::MAX) {
                return Ok(Some(
                    self.transition_transaction(
                        &row.vault_id,
                        &row.id,
                        V2TransactionStateEnum::Declined,
                        None,
                        None,
                        Some("exceeds policy autoDeclineAbove threshold".into()),
                    )
                    .await?,
                ));
            }
        }
        Ok(None)
    }

    async fn auto_confirm_steps(
        &self,
        mut row: TransactionRow,
        delay_ms: u64,
    ) -> Result<TransactionRow, TxError> {
        const STEPS: &[V2TransactionStateEnum] = &[
            V2TransactionStateEnum::Signed,
            V2TransactionStateEnum::Published,
            V2TransactionStateEnum::Mined,
            V2TransactionStateEnum::Confirmed,
        ];
        for &state in STEPS {
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            row = self
                .transition_transaction(&row.vault_id, &row.id, state, None, None, None)
                .await?;
        }
        Ok(row)
    }

    /// Force-transition a transaction to `target_state`, settling/releasing balances and emitting
    /// `TRANSACTION_STATE_UPDATED`.
    pub async fn transition_transaction(
        &self,
        vault_id: &str,
        tx_id: &str,
        target_state: V2TransactionStateEnum,
        hash_override: Option<String>,
        block_override: Option<String>,
        error: Option<String>,
    ) -> Result<TransactionRow, TxError> {
        let (_, row) = self
            .transition_transaction_guarded(
                vault_id,
                tx_id,
                target_state,
                TransitionGuard::Any,
                hash_override,
                block_override,
                error,
            )
            .await?;
        Ok(row)
    }

    /// Transition a transaction while enforcing `guard` atomically inside the OCC SQL transaction,
    /// returning `(previous_state, updated_row)`.
    #[expect(
        clippy::too_many_arguments,
        reason = "explicit transition target, guard, and optional field overrides"
    )]
    pub async fn transition_transaction_guarded(
        &self,
        vault_id: &str,
        tx_id: &str,
        target_state: V2TransactionStateEnum,
        guard: TransitionGuard,
        hash_override: Option<String>,
        block_override: Option<String>,
        error: Option<String>,
    ) -> Result<(String, TransactionRow), TxError> {
        let state_str = enum_to_wire(target_state);
        let overrides = TransitionOverrides {
            hash: hash_override.as_deref(),
            block: block_override.as_deref(),
            error: error.as_deref(),
        };
        let (prev_state, row) = with_occ_retry(
            || {
                self.apply_transition_occ_tx(
                    vault_id,
                    tx_id,
                    target_state,
                    &state_str,
                    guard,
                    overrides,
                )
            },
            is_tx_conflict,
        )
        .await?;

        self.webhooks
            .emit(
                vault_id,
                "TRANSACTION_STATE_UPDATED",
                "TRANSACTION",
                &utilars::TransactionRef::resource_name(&row.vault_id, &row.id),
                Some(json!({
                    "transactionStateUpdated": { "newState": state_str }
                })),
                &self.faults,
                &self.clock,
            )
            .await;

        Ok((prev_state, row))
    }

    async fn apply_transition_occ_tx(
        &self,
        vault_id: &str,
        tx_id: &str,
        target_state: V2TransactionStateEnum,
        state_str: &str,
        guard: TransitionGuard,
        overrides: TransitionOverrides<'_>,
    ) -> Result<(String, TransactionRow), TxError> {
        let mut db_tx = self.store.begin().await?;
        let mut row = self
            .store
            .get_transaction_tx(&mut db_tx, vault_id, tx_id)
            .await?
            .ok_or_else(|| TxError::NotFound(format!("transaction `{tx_id}`")))?;
        let prev_state = row.state.clone();
        check_transition_guard(guard, tx_id, &prev_state)?;
        let expected_ver = row.version;

        apply_transition_fields(
            &mut row,
            target_state,
            state_str,
            self.clock.now_utc(),
            overrides,
        );

        if !row.settled {
            if target_state == V2TransactionStateEnum::Confirmed {
                self.settle_on_confirm_tx(&mut db_tx, &row).await?;
                row.settled = true;
                row.reserved = false;
            } else if is_terminal_failure(target_state) {
                self.release_on_failure_tx(&mut db_tx, vault_id, &row)
                    .await?;
                row.settled = true;
                row.reserved = false;
            }
        }
        if !self
            .store
            .cas_transaction_tx(&mut db_tx, &row, expected_ver)
            .await?
        {
            return Err(TxError::Ledger(LedgerError::Conflict));
        }
        db_tx.commit().await?;
        row.version = expected_ver + 1;
        Ok((prev_state, row))
    }

    async fn release_on_failure_tx(
        &self,
        db_tx: &mut DbTx<'_>,
        vault_id: &str,
        row: &TransactionRow,
    ) -> Result<(), TxError> {
        if !row.reserved {
            return Ok(());
        }
        if let (Some(wid), Some(aid)) = (&row.source_wallet_id, &row.asset_id) {
            let total: Decimal = row
                .destinations
                .iter()
                .filter_map(|(_, a)| parse_decimal(a).ok())
                .sum();
            release_reservation_tx(
                &self.store,
                db_tx,
                vault_id,
                wid,
                &row.source_address_id,
                aid,
                total,
            )
            .await?;
        }
        Ok(())
    }

    async fn settle_on_confirm_tx(
        &self,
        db_tx: &mut DbTx<'_>,
        row: &TransactionRow,
    ) -> Result<(), TxError> {
        let Some(aid) = &row.asset_id else {
            return Ok(());
        };
        let dests: Vec<(String, Decimal)> = row
            .destinations
            .iter()
            .filter_map(|(d, a)| parse_decimal(a).ok().map(|v| (d.clone(), v)))
            .collect();
        if dests.is_empty() {
            return Ok(());
        }
        if row.direction == "INCOMING" {
            if let Some(from_addr) = &row.from_address {
                if self
                    .store
                    .get_external_balance_tx(db_tx, from_addr, aid)
                    .await?
                    .is_some()
                {
                    let total: Decimal = dests.iter().map(|(_, amt)| *amt).sum();
                    let _ = mutate_external_balance_tx(
                        &self.store,
                        db_tx,
                        from_addr,
                        aid,
                        BalanceMutationMode::Debit,
                        &total.normalize().to_string(),
                        None,
                    )
                    .await?;
                }
            }
            for (d, amt) in &dests {
                credit_destination_tx(&self.store, db_tx, aid, d, *amt).await?;
            }
        } else if let Some(wid) = &row.source_wallet_id {
            settle_outgoing_confirmed_tx(
                &self.store,
                db_tx,
                &row.vault_id,
                wid,
                &row.source_address_id,
                aid,
                &dests,
            )
            .await?;
        }
        Ok(())
    }

    /// Cast a vote (`APPROVE` / `DECLINE`) on a transaction request.
    pub async fn vote_transaction(
        &self,
        vault_id: &str,
        tx_id: &str,
        voter: &str,
        vote: V2VoteOnTransactionRequestRequestVote,
    ) -> Result<TransactionRow, TxError> {
        let existing = self
            .store
            .get_transaction(vault_id, tx_id)
            .await?
            .ok_or_else(|| TxError::NotFound(format!("transaction `{tx_id}`")))?;
        if is_terminal_state(&existing.state) || existing.state != "AWAITING_APPROVAL" {
            return Err(TxError::FailedPrecondition(format!(
                "cannot vote on transaction `{tx_id}` in state `{}`",
                existing.state
            )));
        }
        let now = self.clock.now_utc();
        let vote_str = match vote {
            V2VoteOnTransactionRequestRequestVote::Approve => "APPROVE",
            V2VoteOnTransactionRequestRequestVote::Deny => "DENY",
            V2VoteOnTransactionRequestRequestVote::EnumUnspecified => "UNSPECIFIED",
        };
        let approve_count = self
            .store
            .record_vote(vault_id, tx_id, voter, vote_str, now)
            .await?;

        if vote == V2VoteOnTransactionRequestRequestVote::Deny {
            let (_, row) = self
                .transition_transaction_guarded(
                    vault_id,
                    tx_id,
                    V2TransactionStateEnum::Declined,
                    TransitionGuard::AwaitingApproval,
                    None,
                    None,
                    Some("declined by voter".into()),
                )
                .await?;
            return Ok(row);
        }

        let cfg = self.effective_config(vault_id).await?;
        if approve_count >= cfg.approval_quorum.max(1) {
            let (_, row) = self
                .transition_transaction_guarded(
                    vault_id,
                    tx_id,
                    V2TransactionStateEnum::Signed,
                    TransitionGuard::AwaitingApproval,
                    None,
                    None,
                    None,
                )
                .await?;
            return Ok(row);
        }

        self.store
            .get_transaction(vault_id, tx_id)
            .await?
            .ok_or_else(|| TxError::NotFound(format!("transaction `{tx_id}`")))
    }

    /// Replace a non-terminal transaction: cancels the original (releasing its reservation) and
    /// creates a new `PUBLISHED` replacement transaction with a fresh ID and hash.
    pub async fn replace_transaction(
        &self,
        vault_id: &str,
        tx_id: &str,
        note: Option<String>,
    ) -> Result<TransactionRow, TxError> {
        let (_, orig) = self
            .transition_transaction_guarded(
                vault_id,
                tx_id,
                V2TransactionStateEnum::Canceled,
                TransitionGuard::NonTerminal,
                None,
                None,
                Some("replaced by caller".into()),
            )
            .await?;

        let cfg = self.effective_config(vault_id).await?;
        let now = self.clock.now_utc();
        let new_id = Uuid::new_v4().simple().to_string();
        let mut replacement = orig.clone();
        replacement.id = utilars::TransactionId::new(&new_id);
        replacement.request_id = None;
        replacement.state = "PUBLISHED".into();
        replacement.tx_hash = Some(generate_tx_hash(&format!("{vault_id}:{new_id}")));
        replacement.block_number = None;
        replacement.error_message = None;
        replacement.settled = false;
        replacement.reserved = false;
        if let Some(n) = note {
            replacement.note = Some(n);
        }
        replacement.created_at = now;
        replacement.updated_at = now;
        replacement.version = 1;

        let total: Decimal = replacement
            .destinations
            .iter()
            .filter_map(|(_, a)| parse_decimal(a).ok())
            .sum();

        let saved = with_occ_retry(
            || {
                let mut candidate = replacement.clone();
                async move {
                    let mut db_tx = self.store.begin().await?;
                    if let (Some(wid), Some(aid)) =
                        (&candidate.source_wallet_id, &candidate.asset_id)
                    {
                        if total > Decimal::ZERO {
                            reserve_balance_tx(
                                &self.store,
                                &mut db_tx,
                                vault_id,
                                wid,
                                &candidate.source_address_id,
                                aid,
                                total,
                                cfg.no_balance_check,
                            )
                            .await?;
                            candidate.reserved = true;
                        }
                    }
                    self.store
                        .insert_transaction_tx(&mut db_tx, &candidate)
                        .await?;
                    db_tx.commit().await?;
                    Ok(candidate)
                }
            },
            is_tx_conflict,
        )
        .await?;

        let resource = utilars::TransactionRef::resource_name(&saved.vault_id, &saved.id);
        self.webhooks
            .emit(
                vault_id,
                "TRANSACTION_CREATED",
                "TRANSACTION",
                &resource,
                None,
                &self.faults,
                &self.clock,
            )
            .await;
        self.webhooks
            .emit(
                vault_id,
                "TRANSACTION_STATE_UPDATED",
                "TRANSACTION",
                &resource,
                Some(json!({ "transactionStateUpdated": { "newState": "PUBLISHED" } })),
                &self.faults,
                &self.clock,
            )
            .await;
        Ok(saved)
    }
}

fn check_transition_guard(
    guard: TransitionGuard,
    tx_id: &str,
    prev_state: &str,
) -> Result<(), TxError> {
    match guard {
        TransitionGuard::Any => Ok(()),
        TransitionGuard::NonTerminal => {
            if is_terminal_state(prev_state) {
                return Err(TxError::FailedPrecondition(format!(
                    "cannot transition transaction `{tx_id}` in terminal state `{prev_state}`"
                )));
            }
            Ok(())
        }
        TransitionGuard::AwaitingApproval => {
            if prev_state != "AWAITING_APPROVAL" {
                return Err(TxError::FailedPrecondition(format!(
                    "cannot vote on transaction `{tx_id}` in state `{prev_state}`"
                )));
            }
            Ok(())
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct TransitionOverrides<'a> {
    hash: Option<&'a str>,
    block: Option<&'a str>,
    error: Option<&'a str>,
}

fn apply_transition_fields(
    row: &mut TransactionRow,
    target_state: V2TransactionStateEnum,
    state_str: &str,
    now: chrono::DateTime<chrono::Utc>,
    overrides: TransitionOverrides<'_>,
) {
    state_str.clone_into(&mut row.state);
    row.updated_at = now;
    if let Some(err) = overrides.error {
        row.error_message = Some(err.to_string());
    }
    if let Some(h) = overrides.hash {
        row.tx_hash = Some(h.to_string());
    } else if matches!(
        target_state,
        V2TransactionStateEnum::Published
            | V2TransactionStateEnum::Mined
            | V2TransactionStateEnum::Confirmed
    ) && row.tx_hash.is_none()
    {
        row.tx_hash = Some(generate_tx_hash(&format!("{}:{}", row.vault_id, row.id)));
    }
    if let Some(b) = overrides.block {
        row.block_number = Some(b.to_string());
    } else if matches!(
        target_state,
        V2TransactionStateEnum::Mined | V2TransactionStateEnum::Confirmed
    ) && row.block_number.is_none()
    {
        row.block_number = Some("21000000".into());
    }
}
