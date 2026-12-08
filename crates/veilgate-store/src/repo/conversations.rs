use sqlx::Row;

use super::now;
use crate::error::{Result, StoreError};
use crate::pool::Store;

#[derive(Debug, Clone, PartialEq)]
pub struct ConversationRow {
    pub id: String,
    pub data: Vec<u8>,
    pub updated_at: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConversationSave {
    pub id: String,
    pub data: Vec<u8>,
    pub size: i64,
}

impl Store {
    pub async fn list_conversations(
        &self,
        user_id: &str,
        since: Option<f64>,
    ) -> Result<(Vec<ConversationRow>, Vec<String>)> {
        let rows = sqlx::query(
            "SELECT id, data, updated_at FROM conversations WHERE user_id = ? \
             AND (? IS NULL OR updated_at > ?) ORDER BY updated_at DESC",
        )
        .bind(user_id)
        .bind(since)
        .bind(since)
        .fetch_all(&self.pool)
        .await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM conversations WHERE user_id = ? ORDER BY updated_at DESC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;
        let items = rows
            .iter()
            .map(|row| {
                Ok(ConversationRow {
                    id: row.try_get("id")?,
                    data: row.try_get("data")?,
                    updated_at: row.try_get("updated_at")?,
                })
            })
            .collect::<Result<_>>()?;
        Ok((items, ids))
    }

    pub async fn sync_conversations(
        &self,
        user_id: &str,
        save: &[ConversationSave],
        delete: &[String],
        max_total_bytes: i64,
    ) -> Result<f64> {
        let when = now();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        for id in delete {
            sqlx::query("DELETE FROM conversations WHERE user_id = ? AND id = ?")
                .bind(user_id)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        for item in save {
            sqlx::query(
                "INSERT INTO conversations (user_id, id, data, size, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (user_id, id) DO UPDATE SET \
                 data = excluded.data, size = excluded.size, updated_at = excluded.updated_at",
            )
            .bind(user_id)
            .bind(&item.id)
            .bind(&item.data)
            .bind(item.size)
            .bind(when)
            .bind(when)
            .execute(&mut *tx)
            .await?;
        }
        let total: i64 = sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(size), 0) AS INTEGER) FROM conversations WHERE user_id = ?",
        )
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;
        if !save.is_empty() && total > max_total_bytes {
            return Err(StoreError::StorageFull(total));
        }
        tx.commit().await?;
        Ok(when)
    }
}
