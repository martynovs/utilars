//! Simulated external counterparty transfer flow (`POST /_test/external/transfer`).

use std::time::Duration;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use utilars::wire::V2TransactionStateEnum;
use uuid::Uuid;

use crate::config::TxMode;
use crate::db::address::generate_tx_hash;
use crate::db::catalog::bare_asset_id;
use crate::db::{DbTx, TransactionRow, WalletAddressRow};
use crate::engine::ledger::{
    mutate_external_balance_tx, parse_decimal, with_occ_retry, BalanceMutationMode,
};
use crate::engine::transactions::{ExternalTransferRequest, ExternalTransferResponse, TxError};
use crate::engine::tx_parser::{is_tx_conflict, wire_to_state};
use crate::engine::Engine;

impl Engine {
    /// Simulate an external counterparty transfer (`POST /_test/external/transfer`).
    pub async fn external_transfer(
        &self,
        req: &ExternalTransferRequest,
    ) -> Result<ExternalTransferResponse, TxError> {
        let amount = parse_decimal(&req.amount)?;
        let asset = bare_asset_id(&req.asset).to_string();
        let tx_hash = req
            .tx_hash
            .clone()
            .unwrap_or_else(|| generate_tx_hash(&Uuid::new_v4().simple().to_string()));

        let inbound = with_occ_retry(
            || async {
                let mut db_tx = self.store.begin().await?;
                let res = if let Some(addr_row) = self
                    .store
                    .find_address_by_value_tx(&mut db_tx, &req.to_address)
                    .await?
                {
                    let row = build_incoming_row(
                        &addr_row,
                        req,
                        &asset,
                        &tx_hash,
                        amount,
                        self.clock.now_utc(),
                    );
                    let tx_name = utilars::TransactionRef::resource_name(&row.vault_id, &row.id);
                    self.store.insert_transaction_tx(&mut db_tx, &row).await?;
                    Some((addr_row, tx_name, row))
                } else {
                    self.settle_external_pair_tx(&mut db_tx, req, &asset, amount)
                        .await?;
                    None
                };
                db_tx.commit().await?;
                Ok(res)
            },
            is_tx_conflict,
        )
        .await?;

        if let Some((addr_row, tx_name, row)) = inbound {
            return self
                .progress_inbound_transfer(addr_row, tx_name, row, req.target_state, tx_hash)
                .await;
        }

        Ok(ExternalTransferResponse {
            transaction_name: None,
            state: req
                .target_state
                .unwrap_or(V2TransactionStateEnum::Confirmed),
            tx_hash,
        })
    }

    async fn settle_external_pair_tx(
        &self,
        db_tx: &mut DbTx<'_>,
        req: &ExternalTransferRequest,
        asset: &str,
        amount: Decimal,
    ) -> Result<(), TxError> {
        let ext_state = req
            .target_state
            .unwrap_or(V2TransactionStateEnum::Confirmed);
        if ext_state != V2TransactionStateEnum::Confirmed {
            return Ok(());
        }
        let amt_str = amount.normalize().to_string();
        if self
            .store
            .get_external_balance_tx(db_tx, &req.from_address, asset)
            .await?
            .is_some()
        {
            let _ = mutate_external_balance_tx(
                &self.store,
                db_tx,
                &req.from_address,
                asset,
                BalanceMutationMode::Debit,
                &amt_str,
                None,
            )
            .await?;
        }
        let _ = mutate_external_balance_tx(
            &self.store,
            db_tx,
            &req.to_address,
            asset,
            BalanceMutationMode::Credit,
            &amt_str,
            None,
        )
        .await?;
        Ok(())
    }

    async fn progress_inbound_transfer(
        &self,
        addr_row: WalletAddressRow,
        tx_name: String,
        row: TransactionRow,
        target_state: Option<V2TransactionStateEnum>,
        tx_hash: String,
    ) -> Result<ExternalTransferResponse, TxError> {
        let tx_id = row.id.clone();
        self.webhooks
            .emit(
                &addr_row.vault_id,
                "TRANSACTION_CREATED",
                "TRANSACTION",
                &tx_name,
                None,
                &self.faults,
                &self.clock,
            )
            .await;

        let cfg = self.effective_config(&addr_row.vault_id).await?;
        let final_row = if let Some(explicit) = target_state {
            if explicit == V2TransactionStateEnum::Published {
                row
            } else {
                self.transition_transaction(
                    &addr_row.vault_id,
                    &tx_id,
                    explicit,
                    Some(tx_hash.clone()),
                    None,
                    None,
                )
                .await?
            }
        } else {
            match cfg.tx_mode {
                TxMode::Auto => {
                    let mut cur = row;
                    for state in [
                        V2TransactionStateEnum::Mined,
                        V2TransactionStateEnum::Confirmed,
                    ] {
                        if cfg.tx_delay_ms > 0 {
                            tokio::time::sleep(Duration::from_millis(cfg.tx_delay_ms)).await;
                        }
                        cur = self
                            .transition_transaction(
                                &addr_row.vault_id,
                                &tx_id,
                                state,
                                Some(tx_hash.clone()),
                                None,
                                None,
                            )
                            .await?;
                    }
                    cur
                }
                TxMode::Manual => match cfg.pause_at_state {
                    V2TransactionStateEnum::Mined | V2TransactionStateEnum::Confirmed => {
                        self.transition_transaction(
                            &addr_row.vault_id,
                            &tx_id,
                            cfg.pause_at_state,
                            Some(tx_hash.clone()),
                            None,
                            None,
                        )
                        .await?
                    }
                    _ => row,
                },
            }
        };
        Ok(ExternalTransferResponse {
            transaction_name: Some(tx_name),
            state: wire_to_state(&final_row.state),
            tx_hash,
        })
    }
}

fn build_incoming_row(
    addr_row: &WalletAddressRow,
    req: &ExternalTransferRequest,
    asset: &str,
    tx_hash: &str,
    amount: Decimal,
    now: DateTime<Utc>,
) -> TransactionRow {
    let to_wallet = utilars::WalletRef::resource_name(&addr_row.vault_id, &addr_row.wallet_id);
    TransactionRow {
        vault_id: addr_row.vault_id.clone(),
        id: Uuid::new_v4().simple().to_string().into(),
        request_id: None,
        external_id: None,
        direction: "INCOMING".into(),
        state: "PUBLISHED".into(),
        sub_type: "NATIVE_TRANSFER".into(),
        network: Some(addr_row.network.clone()),
        asset_id: Some(asset.into()),
        source_wallet_id: None,
        source_address_id: utilars::AddressId::EMPTY,
        from_wallet: None,
        to_wallet: Some(to_wallet.clone()),
        from_address: Some(req.from_address.clone()),
        to_address: Some(req.to_address.clone()),
        sponsor: None,
        tx_hash: Some(tx_hash.into()),
        block_number: None,
        spam: false,
        note: req.memo.clone(),
        error_message: None,
        pending_approver: None,
        reserved: false,
        settled: false,
        destinations: vec![(req.to_address.clone(), amount.normalize().to_string())],
        created_at: now,
        updated_at: now,
        version: 1,
    }
}
