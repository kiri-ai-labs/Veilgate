use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;

use crate::error::Result;
use crate::pool::Store;
use crate::repo::now;

pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

pub fn audit_hash(prev_hash: &str, entry: &Value) -> String {
    let text = format!("{prev_hash}|{}", sorted_json(entry));
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AuditEntry {
    pub seq: i64,
    pub created_at: f64,
    pub request_id: Option<String>,
    pub event: String,
    pub detail: Value,
    pub prev_hash: String,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AuditVerification {
    pub ok: bool,
    pub entries: usize,
    pub first_invalid_seq: Option<i64>,
}

impl Store {
    pub async fn append_audit(
        &self,
        event: &str,
        request_id: Option<&str>,
        detail: &Value,
    ) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let last: Option<String> =
            sqlx::query_scalar("SELECT hash FROM audit ORDER BY seq DESC LIMIT 1")
                .fetch_optional(&mut *tx)
                .await?;
        let prev_hash = last.unwrap_or_else(|| GENESIS_HASH.to_string());
        let created_at = now();
        let entry = json!({
            "created_at": created_at,
            "request_id": request_id,
            "event": event,
            "detail": detail,
        });
        sqlx::query(
            "INSERT INTO audit (created_at, request_id, event, detail, prev_hash, hash) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(created_at)
        .bind(request_id)
        .bind(event)
        .bind(sorted_json(detail))
        .bind(&prev_hash)
        .bind(audit_hash(&prev_hash, &entry))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn audit_entries(&self, since: Option<f64>, limit: i64) -> Result<Vec<AuditEntry>> {
        let rows = match since {
            Some(since) => {
                sqlx::query("SELECT * FROM audit WHERE created_at >= ? ORDER BY seq LIMIT ?")
                    .bind(since)
                    .bind(limit)
                    .fetch_all(&self.pool)
                    .await?
            }
            None => {
                let mut rows = sqlx::query("SELECT * FROM audit ORDER BY seq DESC LIMIT ?")
                    .bind(limit)
                    .fetch_all(&self.pool)
                    .await?;
                rows.reverse();
                rows
            }
        };
        rows.iter().map(entry_from_row).collect()
    }

    pub async fn verify_audit(&self) -> Result<AuditVerification> {
        let rows = sqlx::query("SELECT * FROM audit ORDER BY seq")
            .fetch_all(&self.pool)
            .await?;
        let mut prev_hash = GENESIS_HASH.to_string();
        for row in &rows {
            let entry = entry_from_row(row)?;
            let hashed = json!({
                "created_at": entry.created_at,
                "request_id": entry.request_id,
                "event": entry.event,
                "detail": entry.detail,
            });
            if entry.prev_hash != prev_hash || entry.hash != audit_hash(&prev_hash, &hashed) {
                return Ok(AuditVerification {
                    ok: false,
                    entries: rows.len(),
                    first_invalid_seq: Some(entry.seq),
                });
            }
            prev_hash = entry.hash;
        }
        Ok(AuditVerification {
            ok: true,
            entries: rows.len(),
            first_invalid_seq: None,
        })
    }
}

fn entry_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<AuditEntry> {
    let detail: String = row.try_get("detail")?;
    Ok(AuditEntry {
        seq: row.try_get("seq")?,
        created_at: row.try_get("created_at")?,
        request_id: row.try_get("request_id")?,
        event: row.try_get("event")?,
        detail: serde_json::from_str(&detail)?,
        prev_hash: row.try_get("prev_hash")?,
        hash: row.try_get("hash")?,
    })
}

fn sorted_json(value: &Value) -> String {
    fn sort(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                Value::Object(
                    keys.into_iter()
                        .map(|k| (k.clone(), sort(&map[k])))
                        .collect(),
                )
            }
            Value::Array(items) => Value::Array(items.iter().map(sort).collect()),
            other => other.clone(),
        }
    }
    sort(value).to_string()
}
