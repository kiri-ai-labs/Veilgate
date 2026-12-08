use serde_json::Value;

use super::now;
use crate::error::Result;
use crate::pool::Store;

impl Store {
    pub async fn load_setting(&self, key: &str) -> Result<Option<Value>> {
        let row: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        row.map(|text| serde_json::from_str(&text).map_err(Into::into))
            .transpose()
    }

    pub async fn save_setting(&self, key: &str, value: &Value) -> Result<()> {
        sqlx::query(
            "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value, \
             updated_at = excluded.updated_at",
        )
        .bind(key)
        .bind(value.to_string())
        .bind(now())
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
