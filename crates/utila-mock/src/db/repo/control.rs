//! Webhook, webhook delivery (`JSONB`), and fault-rule queries on [`SqlRepo`].

use anyhow::Result;
use chrono::{DateTime, Utc};
use sqlx::Row as _;

use crate::db::repo::rows::decompose_fault_action;
use crate::db::repo::SqlRepo;
use crate::db::DbDialect;
use crate::faults::FaultRule;
use crate::webhooks::{WebhookDelivery, WebhookTarget};

impl<DB> SqlRepo<DB>
where
    DB: DbDialect,
    for<'q> DB::Arguments<'q>: sqlx::IntoArguments<'q, DB>,
    for<'c> &'c mut DB::Connection: sqlx::Executor<'c, Database = DB>,
    for<'c> &'c sqlx::Pool<DB>: sqlx::Executor<'c, Database = DB>,
    for<'a> String: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> &'a str: sqlx::Encode<'a, DB> + sqlx::Type<DB>,
    for<'a> Option<String>: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> Option<&'a str>: sqlx::Encode<'a, DB> + sqlx::Type<DB>,
    for<'a> bool: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> i32: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> Option<i32>: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> i64: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> Option<i64>: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> DateTime<Utc>: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> Option<DateTime<Utc>>: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> sqlx::types::Json<serde_json::Value>:
        sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> DB::Amount: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    for<'a> Option<DB::Amount>: sqlx::Encode<'a, DB> + sqlx::Decode<'a, DB> + sqlx::Type<DB>,
    usize: sqlx::ColumnIndex<DB::Row>,
    for<'a> &'a str: sqlx::ColumnIndex<DB::Row>,
{
    pub(super) async fn upsert_webhook_impl(&self, t: &WebhookTarget) -> Result<()> {
        let mut db_tx = self.pool.begin().await?;
        let sql = DB::sql(
            "INSERT INTO webhooks (id, url, vault_id, filter_event_types, enabled, created_at) \
             VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET url = excluded.url, \
             filter_event_types = excluded.filter_event_types, enabled = excluded.enabled",
        );
        sqlx::query::<DB>(&sql)
            .bind(t.id.as_str())
            .bind(t.url.as_str())
            .bind(t.vault_id.as_deref())
            .bind(t.event_types.is_some())
            .bind(t.enabled)
            .bind(t.created_at)
            .execute(&mut *db_tx)
            .await?;

        let del_sql = DB::sql("DELETE FROM webhook_event_types WHERE webhook_id = ?");
        sqlx::query::<DB>(&del_sql)
            .bind(t.id.as_str())
            .execute(&mut *db_tx)
            .await?;
        if let Some(events) = &t.event_types {
            let ins_sql = DB::sql(
                "INSERT INTO webhook_event_types (webhook_id, seq, event_type) VALUES (?, ?, ?)",
            );
            for (seq, ev) in events.iter().enumerate() {
                sqlx::query::<DB>(&ins_sql)
                    .bind(t.id.as_str())
                    .bind(i32::try_from(seq).unwrap_or(0))
                    .bind(ev.as_str())
                    .execute(&mut *db_tx)
                    .await?;
            }
        }
        db_tx.commit().await?;
        Ok(())
    }

    pub(super) async fn delete_webhook_row_impl(&self, id: &str) -> Result<bool> {
        let mut db_tx = self.pool.begin().await?;
        let del_ev = DB::sql("DELETE FROM webhook_event_types WHERE webhook_id = ?");
        sqlx::query::<DB>(&del_ev)
            .bind(id)
            .execute(&mut *db_tx)
            .await?;
        let sql = DB::sql("DELETE FROM webhooks WHERE id = ?");
        let res = sqlx::query::<DB>(&sql)
            .bind(id)
            .execute(&mut *db_tx)
            .await?;
        db_tx.commit().await?;
        Ok(DB::rows_affected(&res) > 0)
    }

    pub(super) async fn list_webhook_rows_impl(&self) -> Result<Vec<WebhookTarget>> {
        let rows = sqlx::query::<DB>(
            "SELECT id, url, vault_id, filter_event_types, enabled, created_at \
             FROM webhooks ORDER BY created_at",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        let ev_sql =
            DB::sql("SELECT event_type FROM webhook_event_types WHERE webhook_id = ? ORDER BY seq");
        for r in &rows {
            let id: String = r.get("id");
            let filter_events: bool = r.get("filter_event_types");
            let event_types = if filter_events {
                let ev_rows = sqlx::query::<DB>(&ev_sql)
                    .bind(id.as_str())
                    .fetch_all(&self.pool)
                    .await?;
                Some(ev_rows.into_iter().map(|er| er.get("event_type")).collect())
            } else {
                None
            };
            out.push(WebhookTarget {
                id,
                url: r.get("url"),
                vault_id: r
                    .get::<Option<String>, _>("vault_id")
                    .map(utilars::VaultId::new),
                event_types,
                enabled: r.get("enabled"),
                created_at: r.get("created_at"),
            });
        }
        Ok(out)
    }

    pub(super) async fn upsert_webhook_delivery_impl(&self, d: &WebhookDelivery) -> Result<()> {
        let status_str = serde_json::to_value(d.status)?
            .as_str()
            .unwrap_or("recorded")
            .to_string();
        let raw_sql = format!(
            "INSERT INTO webhook_deliveries (\
             id, webhook_id, url, vault_id, event_type, resource, status, http_status, attempts, \
             signature_header, payload, error, created_at, delivered_at\
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, {}, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET \
             status = excluded.status, http_status = excluded.http_status, \
             attempts = excluded.attempts, error = excluded.error, delivered_at = excluded.delivered_at",
            DB::JSONB_INSERT_EXPR,
        );
        let sql = DB::sql(&raw_sql);
        sqlx::query::<DB>(&sql)
            .bind(d.id.as_str())
            .bind(d.webhook_id.as_deref())
            .bind(d.url.as_deref())
            .bind(d.vault_id.as_str())
            .bind(d.event_type.as_str())
            .bind(d.resource.as_str())
            .bind(status_str)
            .bind(d.http_status.map(i32::from))
            .bind(i32::try_from(d.attempts).unwrap_or(i32::MAX))
            .bind(d.signature_header.as_str())
            .bind(sqlx::types::Json(d.payload.clone()))
            .bind(d.error.as_deref())
            .bind(d.created_at)
            .bind(d.delivered_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub(super) async fn list_webhook_delivery_rows_impl(&self) -> Result<Vec<WebhookDelivery>> {
        let raw_sql = format!(
            "SELECT id, webhook_id, url, vault_id, event_type, resource, status, http_status, \
             attempts, signature_header, {}, error, created_at, delivered_at \
             FROM webhook_deliveries ORDER BY created_at",
            DB::JSONB_SELECT_COL,
        );
        let rows = sqlx::query::<DB>(&raw_sql).fetch_all(&self.pool).await?;
        Ok(rows.iter().map(Self::row_to_delivery).collect())
    }

    pub(super) async fn upsert_fault_rule_impl(&self, f: &FaultRule) -> Result<()> {
        let mut db_tx = self.pool.begin().await?;
        let action_cols = decompose_fault_action(&f.action);
        let sql = DB::sql(
            "INSERT INTO fault_rules (\
             id, match_method, match_path_pattern, match_vault_id, match_wallet_id, match_asset, \
             match_destination_address, match_filter_events, action_kind, action_status, \
             action_code, action_message, action_delay_ms, action_tx_state, action_count, \
             remaining, hits, created_at\
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET remaining = excluded.remaining, hits = excluded.hits",
        );
        sqlx::query::<DB>(&sql)
            .bind(f.id.as_str())
            .bind(f.match_rule.method.as_deref())
            .bind(f.match_rule.path_pattern.as_deref())
            .bind(f.match_rule.vault_id.as_deref())
            .bind(f.match_rule.wallet_id.as_deref())
            .bind(f.match_rule.asset.as_deref())
            .bind(f.match_rule.destination_address.as_deref())
            .bind(f.match_rule.event_types.is_some())
            .bind(action_cols.kind)
            .bind(action_cols.status)
            .bind(action_cols.code)
            .bind(action_cols.message.as_deref())
            .bind(action_cols.delay_ms)
            .bind(action_cols.tx_state.as_deref())
            .bind(action_cols.count)
            .bind(f.remaining.map(|v| i32::try_from(v).unwrap_or(i32::MAX)))
            .bind(i64::try_from(f.hits).unwrap_or(i64::MAX))
            .bind(f.created_at)
            .execute(&mut *db_tx)
            .await?;

        let del_ev = DB::sql("DELETE FROM fault_rule_event_types WHERE fault_rule_id = ?");
        sqlx::query::<DB>(&del_ev)
            .bind(f.id.as_str())
            .execute(&mut *db_tx)
            .await?;
        if let Some(events) = &f.match_rule.event_types {
            let ins_ev = DB::sql(
                "INSERT INTO fault_rule_event_types (fault_rule_id, seq, event_type) VALUES (?, ?, ?)",
            );
            for (seq, ev) in events.iter().enumerate() {
                sqlx::query::<DB>(&ins_ev)
                    .bind(f.id.as_str())
                    .bind(i32::try_from(seq).unwrap_or(0))
                    .bind(ev.as_str())
                    .execute(&mut *db_tx)
                    .await?;
            }
        }
        db_tx.commit().await?;
        Ok(())
    }

    pub(super) async fn delete_fault_rule_row_impl(&self, id: &str) -> Result<bool> {
        let mut db_tx = self.pool.begin().await?;
        let del_ev = DB::sql("DELETE FROM fault_rule_event_types WHERE fault_rule_id = ?");
        sqlx::query::<DB>(&del_ev)
            .bind(id)
            .execute(&mut *db_tx)
            .await?;
        let sql = DB::sql("DELETE FROM fault_rules WHERE id = ?");
        let res = sqlx::query::<DB>(&sql)
            .bind(id)
            .execute(&mut *db_tx)
            .await?;
        db_tx.commit().await?;
        Ok(DB::rows_affected(&res) > 0)
    }

    pub(super) async fn clear_fault_rule_rows_impl(&self) -> Result<()> {
        let mut db_tx = self.pool.begin().await?;
        sqlx::query::<DB>("DELETE FROM fault_rule_event_types")
            .execute(&mut *db_tx)
            .await?;
        sqlx::query::<DB>("DELETE FROM fault_rules")
            .execute(&mut *db_tx)
            .await?;
        db_tx.commit().await?;
        Ok(())
    }

    pub(super) async fn list_fault_rule_rows_impl(&self) -> Result<Vec<FaultRule>> {
        let rows = sqlx::query::<DB>(
            "SELECT id, match_method, match_path_pattern, match_vault_id, match_wallet_id, \
             match_asset, match_destination_address, match_filter_events, action_kind, \
             action_status, action_code, action_message, action_delay_ms, action_tx_state, \
             action_count, remaining, hits, created_at FROM fault_rules ORDER BY created_at",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        let ev_sql = DB::sql(
            "SELECT event_type FROM fault_rule_event_types WHERE fault_rule_id = ? ORDER BY seq",
        );
        for r in &rows {
            let id: String = r.get("id");
            let filter_events: bool = r.get("match_filter_events");
            let event_types = if filter_events {
                let ev_rows = sqlx::query::<DB>(&ev_sql)
                    .bind(id.as_str())
                    .fetch_all(&self.pool)
                    .await?;
                Some(ev_rows.into_iter().map(|er| er.get("event_type")).collect())
            } else {
                None
            };
            if let Some(rule) = Self::row_to_fault(r, event_types) {
                out.push(rule);
            }
        }
        Ok(out)
    }
}
