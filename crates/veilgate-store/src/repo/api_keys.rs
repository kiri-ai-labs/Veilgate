use serde::Serialize;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;
use veilgate_core::id::{random_base64url, random_hex};

use super::{key_hash, month_start, now};
use crate::error::Result;
use crate::pool::Store;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ApiKeyView {
    pub id: String,
    pub name: String,
    pub prefix: String,
    pub created_at: f64,
    pub revoked_at: Option<f64>,
    pub last_used_at: Option<f64>,
    pub allow_cloud: bool,
    pub monthly_budget_usd: Option<f64>,
    pub rate_limit_per_minute: Option<i64>,
    pub redact_off: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub month_cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub month_requests: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Principal {
    pub api_key_id: Option<String>,
    pub allow_cloud: bool,
    pub monthly_budget_usd: Option<f64>,
    pub rate_limit_per_minute: Option<i64>,
    pub user_id: Option<String>,
    pub username: Option<String>,
    pub is_admin: bool,
    pub redact_off: Vec<String>,
}

impl Principal {
    pub fn anonymous() -> Self {
        Self {
            allow_cloud: true,
            ..Self::default()
        }
    }

    pub fn usage_scope(&self) -> (Option<&str>, Option<&str>) {
        (
            self.api_key_id.as_deref(),
            if self.is_admin {
                None
            } else {
                self.user_id.as_deref()
            },
        )
    }

    pub fn from_key(key: &ApiKeyView) -> Self {
        Self {
            api_key_id: Some(key.id.clone()),
            allow_cloud: key.allow_cloud,
            monthly_budget_usd: key.monthly_budget_usd,
            rate_limit_per_minute: key.rate_limit_per_minute,
            redact_off: key.redact_off.clone(),
            ..Self::default()
        }
    }

    pub fn from_user(user: &super::users::UserView) -> Self {
        Self {
            api_key_id: None,
            allow_cloud: true,
            user_id: Some(user.id.clone()),
            username: Some(user.username.clone()),
            is_admin: user.is_admin,
            monthly_budget_usd: user.monthly_budget_usd,
            redact_off: user.redact_off.clone(),
            ..Self::default()
        }
    }
}

fn redact_off_of(row: &SqliteRow) -> Vec<String> {
    row.try_get::<Option<String>, _>("redact_off")
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn view(row: &SqliteRow) -> Result<ApiKeyView> {
    Ok(ApiKeyView {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        prefix: row.try_get("prefix")?,
        created_at: row.try_get("created_at")?,
        revoked_at: row.try_get("revoked_at")?,
        last_used_at: row.try_get("last_used_at")?,
        allow_cloud: row.try_get::<i64, _>("allow_cloud")? != 0,
        monthly_budget_usd: row.try_get("monthly_budget_usd")?,
        rate_limit_per_minute: row.try_get("rate_limit_per_minute")?,
        redact_off: redact_off_of(row),
        month_cost_usd: row.try_get("month_cost_usd").ok(),
        month_requests: row.try_get("month_requests").ok(),
    })
}

impl Store {
    pub async fn create_key(
        &self,
        name: &str,
        allow_cloud: bool,
        monthly_budget_usd: Option<f64>,
        rate_limit_per_minute: Option<i64>,
    ) -> Result<(ApiKeyView, String)> {
        let secret = format!("ugk_{}", random_base64url(32));
        let id = format!("key_{}", random_hex(6));
        let prefix: String = secret.chars().take(10).collect();
        let created_at = now();
        sqlx::query(
            "INSERT INTO api_keys (id, name, prefix, key_hash, created_at, allow_cloud, \
             monthly_budget_usd, rate_limit_per_minute) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(name)
        .bind(&prefix)
        .bind(key_hash(&secret))
        .bind(created_at)
        .bind(i64::from(allow_cloud))
        .bind(monthly_budget_usd)
        .bind(rate_limit_per_minute)
        .execute(&self.pool)
        .await?;
        Ok((
            ApiKeyView {
                id,
                name: name.to_string(),
                prefix,
                created_at,
                revoked_at: None,
                last_used_at: None,
                allow_cloud,
                monthly_budget_usd,
                rate_limit_per_minute,
                redact_off: Vec::new(),
                month_cost_usd: None,
                month_requests: None,
            },
            secret,
        ))
    }

    pub async fn list_keys(&self) -> Result<Vec<ApiKeyView>> {
        let rows = sqlx::query(
            "SELECT api_keys.*, CAST(COALESCE(SUM(requests.cost_usd), 0) AS REAL) AS month_cost_usd, \
             COUNT(requests.id) AS month_requests \
             FROM api_keys LEFT JOIN requests \
               ON requests.api_key_id = api_keys.id AND requests.created_at >= ? \
             GROUP BY api_keys.id ORDER BY api_keys.created_at",
        )
        .bind(month_start())
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(view).collect()
    }

    pub async fn revoke_key(&self, key_id: &str) -> Result<bool> {
        let result =
            sqlx::query("UPDATE api_keys SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
                .bind(now())
                .bind(key_id)
                .execute(&self.pool)
                .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn find_key(&self, secret: &str) -> Result<Option<ApiKeyView>> {
        let Some(row) =
            sqlx::query("SELECT * FROM api_keys WHERE key_hash = ? AND revoked_at IS NULL")
                .bind(key_hash(secret))
                .fetch_optional(&self.pool)
                .await?
        else {
            return Ok(None);
        };
        let found = view(&row)?;
        sqlx::query("UPDATE api_keys SET last_used_at = ? WHERE id = ?")
            .bind(now())
            .bind(&found.id)
            .execute(&self.pool)
            .await?;
        Ok(Some(found))
    }

    pub async fn has_keys(&self) -> Result<bool> {
        Ok(sqlx::query("SELECT 1 FROM api_keys LIMIT 1")
            .fetch_optional(&self.pool)
            .await?
            .is_some())
    }
}
