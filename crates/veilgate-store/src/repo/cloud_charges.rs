use sqlx::SqlitePool;

use super::{month_start_at, now};
use crate::error::Result;
use crate::pool::Store;
use crate::repo::usage::Scope;

fn spend_sql(column: Option<&str>) -> String {
    let scope = column
        .map(|column| format!("{column} = ? AND "))
        .unwrap_or_default();
    format!(
        "COALESCE((SELECT SUM(cost_usd) FROM requests \
         WHERE {scope}created_at >= ? AND NOT EXISTS \
         (SELECT 1 FROM cloud_charges WHERE request_id = requests.id)), 0.0) + \
         COALESCE((SELECT SUM(cost_usd) FROM cloud_charges WHERE {scope}created_at >= ?), 0.0)"
    )
}

async fn spend(pool: &SqlitePool, column: &str, id: &str) -> Result<f64> {
    let month = month_start_at(now());
    Ok(
        sqlx::query_scalar(&format!("SELECT CAST({} AS REAL)", spend_sql(Some(column))))
            .bind(id)
            .bind(month)
            .bind(id)
            .bind(month)
            .fetch_one(pool)
            .await?,
    )
}

impl Store {
    pub async fn month_spend(&self, key_id: &str) -> Result<f64> {
        spend(&self.pool, "api_key_id", key_id).await
    }

    pub async fn user_month_spend(&self, user_id: &str) -> Result<f64> {
        spend(&self.pool, "user_id", user_id).await
    }

    pub async fn site_month_spend(&self) -> Result<f64> {
        let month = month_start_at(now());
        Ok(
            sqlx::query_scalar(&format!("SELECT CAST({} AS REAL)", spend_sql(None)))
                .bind(month)
                .bind(month)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    /// SQLite serializes this write statement with other writers. Keep the charge
    /// if the provider never reports usage, including on cancellation or shutdown.
    pub async fn reserve_cloud_charge(
        &self,
        id: &str,
        request_id: &str,
        scope: Scope<'_>,
        estimate: f64,
        budget: Option<f64>,
        site_budget: Option<f64>,
    ) -> Result<bool> {
        let created_at = now();
        let month = month_start_at(created_at);
        let sql = format!(
            "INSERT INTO cloud_charges (id, request_id, api_key_id, user_id, created_at, cost_usd) \
             SELECT ?, ?, ?, ?, ?, ? WHERE (? IS NULL OR ? IS NULL OR ({}) + ? <= ?) \
             AND (? IS NULL OR ? IS NULL OR ({}) + ? <= ?) \
             AND (? IS NULL OR ({}) + ? <= ?)",
            spend_sql(Some("api_key_id")),
            spend_sql(Some("user_id")),
            spend_sql(None),
        );
        let result = sqlx::query(&sql)
            .bind(id)
            .bind(request_id)
            .bind(scope.api_key_id)
            .bind(scope.user_id)
            .bind(created_at)
            .bind(estimate)
            .bind(budget)
            .bind(scope.api_key_id)
            .bind(scope.api_key_id)
            .bind(month)
            .bind(scope.api_key_id)
            .bind(month)
            .bind(estimate)
            .bind(budget)
            .bind(budget)
            .bind(scope.user_id)
            .bind(scope.user_id)
            .bind(month)
            .bind(scope.user_id)
            .bind(month)
            .bind(estimate)
            .bind(budget)
            .bind(site_budget)
            .bind(month)
            .bind(month)
            .bind(estimate)
            .bind(site_budget)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn settle_cloud_charge(&self, id: &str, actual_usd: f64) -> Result<()> {
        sqlx::query("UPDATE cloud_charges SET cost_usd = ?, estimated = 0 WHERE id = ?")
            .bind(actual_usd)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn cloud_charges_for(&self, request_id: &str) -> Result<Option<(f64, bool)>> {
        Ok(sqlx::query_as(
            "SELECT SUM(cost_usd), MAX(estimated) FROM cloud_charges \
             WHERE request_id = ? HAVING COUNT(*) > 0",
        )
        .bind(request_id)
        .fetch_optional(&self.pool)
        .await?)
    }
}
