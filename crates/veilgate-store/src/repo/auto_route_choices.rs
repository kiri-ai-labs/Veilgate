use super::now;
use crate::error::Result;
use crate::pool::Store;

impl Store {
    pub async fn approved_auto_route(&self, fingerprint: &str) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, bool>(
            "SELECT COALESCE((SELECT feedback.rating = 1
             FROM auto_route_choices JOIN feedback USING (request_id)
             WHERE fingerprint = ? AND expires_at > ?
             ORDER BY feedback.created_at DESC, request_id DESC LIMIT 1), 0)",
        )
        .bind(fingerprint)
        .bind(now())
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn record_auto_route(&self, fingerprint: &str, request_id: &str) -> Result<()> {
        let current = now();
        sqlx::query("DELETE FROM auto_route_choices WHERE expires_at <= ?")
            .bind(current)
            .execute(&self.pool)
            .await?;
        sqlx::query(
            "INSERT INTO auto_route_choices (fingerprint, request_id, expires_at)
             SELECT ?, id, ? FROM requests WHERE id = ? AND status = 'ok'
             ON CONFLICT DO NOTHING",
        )
        .bind(fingerprint)
        .bind(current + 7.0 * 86_400.0)
        .bind(request_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
