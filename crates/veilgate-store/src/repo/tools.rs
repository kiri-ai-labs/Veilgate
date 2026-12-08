use serde::Serialize;
use serde_json::Value;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;
use veilgate_core::id::random_hex;

use super::now;
use crate::error::{Result, StoreError};
use crate::pool::Store;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolItem {
    pub id: String,
    pub owner_id: Option<String>,
    pub kind: String,
    pub name: String,
    pub config: Value,
    pub created_at: f64,
    pub updated_at: f64,
}

fn tool_item(row: &SqliteRow) -> Result<ToolItem> {
    let config: String = row.try_get("config")?;
    Ok(ToolItem {
        id: row.try_get("id")?,
        owner_id: row.try_get("owner_id")?,
        kind: row.try_get("kind")?,
        name: row.try_get("name")?,
        config: serde_json::from_str(&config)?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

impl Store {
    pub async fn list_tool_items(
        &self,
        user_id: Option<&str>,
        kind: Option<&str>,
    ) -> Result<Vec<ToolItem>> {
        let rows = sqlx::query(
            "SELECT * FROM tool_items WHERE (owner_id IS NULL OR owner_id = ?) \
             AND (? IS NULL OR kind = ?) ORDER BY owner_id IS NULL, name",
        )
        .bind(user_id)
        .bind(kind)
        .bind(kind)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(tool_item).collect()
    }

    pub async fn get_tool_item(&self, item_id: &str) -> Result<Option<ToolItem>> {
        let row = sqlx::query("SELECT * FROM tool_items WHERE id = ?")
            .bind(item_id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(tool_item).transpose()
    }

    pub async fn save_tool_item(
        &self,
        item_id: Option<&str>,
        owner_id: Option<&str>,
        kind: &str,
        name: &str,
        config: &Value,
    ) -> Result<ToolItem> {
        let when = now();
        let id = item_id
            .map(str::to_string)
            .unwrap_or_else(|| random_hex(16));
        let saved = sqlx::query(
            "INSERT INTO tool_items (id, owner_id, kind, name, config, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT (id) DO UPDATE SET \
             name = excluded.name, config = excluded.config, updated_at = excluded.updated_at",
        )
        .bind(&id)
        .bind(owner_id)
        .bind(kind)
        .bind(name)
        .bind(config.to_string())
        .bind(when)
        .bind(when)
        .execute(&self.pool)
        .await;
        match saved {
            Ok(_) => {}
            Err(sqlx::Error::Database(db))
                if db.is_unique_violation()
                    || db.is_foreign_key_violation()
                    || db.is_check_violation() =>
            {
                return Err(StoreError::DuplicateToolItem {
                    kind: kind.to_string(),
                    name: name.to_string(),
                });
            }
            Err(other) => return Err(other.into()),
        }
        self.get_tool_item(&id)
            .await?
            .ok_or_else(|| StoreError::UnknownUser(id))
    }

    pub async fn delete_tool_item(&self, item_id: &str) -> Result<bool> {
        let result = sqlx::query("DELETE FROM tool_items WHERE id = ?")
            .bind(item_id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn count_tool_items(&self, owner_id: Option<&str>) -> Result<i64> {
        Ok(
            sqlx::query_scalar("SELECT COUNT(*) FROM tool_items WHERE owner_id IS ?")
                .bind(owner_id)
                .fetch_one(&self.pool)
                .await?,
        )
    }
}
