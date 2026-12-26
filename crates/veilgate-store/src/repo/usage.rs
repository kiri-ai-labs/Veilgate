use serde_json::{Map, Value, json};

use super::{now, row_to_map};
use crate::error::Result;
use crate::pool::Store;

pub fn token_cost(
    prompt_tokens: u64,
    completion_tokens: u64,
    input_per_million: f64,
    output_per_million: f64,
) -> f64 {
    (prompt_tokens as f64 * input_per_million + completion_tokens as f64 * output_per_million)
        / 1_000_000.0
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageRecord {
    pub id: String,
    pub status: String,
    pub error: Option<String>,
    pub api_key_id: Option<String>,
    pub user_id: Option<String>,
    pub provider: Option<String>,
    pub provider_name: Option<String>,
    pub model: Option<String>,
    pub rule: Option<String>,
    /// The kind of task, such as `translate`, when it is known.
    pub task: Option<String>,
    pub context_chars: i64,
    pub first_text_ms: Option<f64>,
    pub truncated: bool,
    pub analysis_source: Option<String>,
    pub personal_data_types: Vec<String>,
    pub redacted_values: i64,
    pub fallback_from: Option<String>,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub analysis_ms: f64,
    pub generation_ms: f64,
    pub total_ms: f64,
    pub cost_usd: f64,
    pub baseline_cost_usd: f64,
    pub price_source: Option<String>,
    pub price_model: Option<String>,
    pub price_match: Option<String>,
    pub baseline_source: Option<String>,
    pub baseline_model: Option<String>,
    pub injection_signals: Vec<String>,
    pub output_redactions: i64,
    pub created_at: f64,
}

impl UsageRecord {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            status: "ok".into(),
            error: None,
            api_key_id: None,
            user_id: None,
            provider: None,
            provider_name: None,
            model: None,
            rule: None,
            task: None,
            context_chars: 0,
            first_text_ms: None,
            truncated: false,
            analysis_source: None,
            personal_data_types: Vec::new(),
            redacted_values: 0,
            fallback_from: None,
            prompt_tokens: 0,
            completion_tokens: 0,
            analysis_ms: 0.0,
            generation_ms: 0.0,
            total_ms: 0.0,
            cost_usd: 0.0,
            baseline_cost_usd: 0.0,
            price_source: None,
            price_model: None,
            price_match: None,
            baseline_source: None,
            baseline_model: None,
            injection_signals: Vec::new(),
            output_redactions: 0,
            created_at: now(),
        }
    }
}

/// What became of one answer.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Reception {
    pub provider: String,
    pub model: String,
    pub task: String,
    /// Who asked: an account or an API key, or nobody in particular.
    pub person: String,
    pub age_days: f64,
    pub rating: Option<i64>,
    /// Another answer was asked for instead.
    pub replaced: bool,
    pub truncated: bool,
    /// Somebody could have rated it: it was read in the dashboard.
    pub shown: bool,
    pub cost_usd: f64,
    pub first_text_ms: Option<f64>,
    pub context_chars: i64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Scope<'a> {
    pub api_key_id: Option<&'a str>,
    pub user_id: Option<&'a str>,
}

fn scope_sql(table: &str) -> String {
    format!(
        "(? IS NULL OR {table}api_key_id = ?) AND (? IS NULL OR {table}user_id = ?)",
        table = table
    )
}

fn round1(value: f64) -> f64 {
    format!("{value:.1}").parse().unwrap_or(value)
}

fn json_list(items: &[String]) -> String {
    serde_json::to_string(items).unwrap_or_else(|_| "[]".into())
}

fn parse_list(value: Option<&Value>) -> Value {
    match value {
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_else(|_| json!([])),
        _ => json!([]),
    }
}

impl Store {
    pub async fn record(&self, record: &UsageRecord) -> Result<()> {
        sqlx::query(
            "INSERT OR REPLACE INTO requests (id, created_at, api_key_id, user_id, status, \
             error, provider, provider_name, model, rule, task_type, context_chars, first_text_ms, truncated, \
             analysis_source, personal_data_types, redacted_values, fallback_from, \
             prompt_tokens, completion_tokens, analysis_ms, generation_ms, total_ms, \
             cost_usd, baseline_cost_usd, price_source, price_model, price_match, \
             baseline_source, baseline_model, injection_signals, output_redactions) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, \
             ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&record.id)
        .bind(record.created_at)
        .bind(&record.api_key_id)
        .bind(&record.user_id)
        .bind(&record.status)
        .bind(&record.error)
        .bind(&record.provider)
        .bind(&record.provider_name)
        .bind(&record.model)
        .bind(&record.rule)
        .bind(&record.task)
        .bind(record.context_chars)
        .bind(record.first_text_ms)
        .bind(record.truncated)
        .bind(&record.analysis_source)
        .bind(json_list(&record.personal_data_types))
        .bind(record.redacted_values)
        .bind(&record.fallback_from)
        .bind(record.prompt_tokens)
        .bind(record.completion_tokens)
        .bind(record.analysis_ms)
        .bind(record.generation_ms)
        .bind(record.total_ms)
        .bind(record.cost_usd)
        .bind(record.baseline_cost_usd)
        .bind(&record.price_source)
        .bind(&record.price_model)
        .bind(&record.price_match)
        .bind(&record.baseline_source)
        .bind(&record.baseline_model)
        .bind(json_list(&record.injection_signals))
        .bind(record.output_redactions)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_feedback(
        &self,
        request_id: &str,
        rating: i64,
        scope: Scope<'_>,
    ) -> Result<bool> {
        let updated = sqlx::query(&format!(
            "INSERT INTO feedback (request_id, rating, created_at) \
             SELECT id, ?, ? FROM requests WHERE id = ? AND {} \
             ON CONFLICT (request_id) DO UPDATE SET rating = excluded.rating, \
             created_at = excluded.created_at",
            scope_sql("")
        ))
        .bind(rating)
        .bind(now())
        .bind(request_id)
        .bind(scope.api_key_id)
        .bind(scope.api_key_id)
        .bind(scope.user_id)
        .bind(scope.user_id)
        .execute(&self.pool)
        .await?;
        Ok(updated.rows_affected() > 0)
    }

    /// Notes that an answer was not good enough and is asked for again.
    /// Returns the provider and the model that gave it.
    pub async fn mark_replaced(
        &self,
        request_id: &str,
        scope: Scope<'_>,
    ) -> Result<Option<(String, String)>> {
        Ok(sqlx::query_as(&format!(
            "UPDATE requests SET replaced = 1 WHERE id = ? AND {} \
             AND provider_name IS NOT NULL AND price_model IS NOT NULL \
             RETURNING provider_name, price_model",
            scope_sql("")
        ))
        .bind(request_id)
        .bind(scope.api_key_id)
        .bind(scope.api_key_id)
        .bind(scope.user_id)
        .bind(scope.user_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// What became of the latest answers to a known kind of task.
    pub async fn receptions(&self, days: f64, limit: i64) -> Result<Vec<Reception>> {
        let now = now();
        Ok(sqlx::query_as(
            "SELECT provider_name AS provider, price_model AS model, task_type AS task, \
             COALESCE(user_id, api_key_id, '') AS person, truncated, \
             (? - requests.created_at) / 86400.0 AS age_days, rating, replaced, \
             api_key_id IS NULL AS shown, cost_usd, first_text_ms, context_chars \
             FROM requests LEFT JOIN feedback ON feedback.request_id = requests.id \
             WHERE requests.created_at >= ? AND status = 'ok' AND task_type IS NOT NULL \
             AND provider_name IS NOT NULL AND price_model IS NOT NULL \
             ORDER BY requests.created_at DESC LIMIT ?",
        )
        .bind(now)
        .bind(now - days * 86_400.0)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn stats(
        &self,
        days: i64,
        tz_offset_minutes: i64,
        scope: Scope<'_>,
    ) -> Result<Map<String, Value>> {
        let since = now() - days as f64 * 86_400.0;
        let offset = (tz_offset_minutes * 60) as f64;
        let plain = scope_sql("");
        let totals_sql = "SELECT \
            COUNT(*) AS requests, \
            COALESCE(SUM(status = 'ok'), 0) AS completed, \
            COALESCE(SUM(status = 'error'), 0) AS failed, \
            COALESCE(SUM(status = 'cancelled'), 0) AS cancelled, \
            COALESCE(SUM(status = 'ok' AND provider = 'local'), 0) AS local, \
            COALESCE(SUM(status = 'ok' AND provider = 'cloud'), 0) AS cloud, \
            COALESCE(SUM(prompt_tokens), 0) AS prompt_tokens, \
            COALESCE(SUM(completion_tokens), 0) AS completion_tokens, \
            COALESCE(SUM(CASE WHEN status = 'ok' AND provider = 'local' THEN completion_tokens END), 0) AS local_completion_tokens, \
            COALESCE(SUM(CASE WHEN status = 'ok' AND provider = 'local' THEN generation_ms END), 0) AS local_generation_ms, \
            COALESCE(SUM(generation_ms), 0) AS generation_ms, \
            COALESCE(SUM(cost_usd), 0) AS cost_usd, \
            COALESCE(SUM(baseline_cost_usd), 0) AS baseline_cost_usd, \
            COALESCE(SUM(personal_data_types != '[]'), 0) AS with_personal_data, \
            COALESCE(SUM(redacted_values), 0) AS redacted_values, \
            COALESCE(SUM(fallback_from IS NOT NULL), 0) AS fallbacks, \
            COALESCE(SUM(analysis_source = 'rules'), 0) AS analysis_rules, \
            COALESCE(SUM(analysis_source = 'cache'), 0) AS analysis_cache, \
            COALESCE(SUM(injection_signals != '[]'), 0) AS injection_flagged, \
            COALESCE(SUM(status = 'blocked'), 0) AS blocked, \
            COALESCE(SUM(output_redactions), 0) AS output_redactions, \
            COALESCE(AVG(CASE WHEN status = 'ok' THEN total_ms END), 0) AS avg_total_ms \
            FROM requests WHERE created_at >= ? AND ";
        let totals = sqlx::query(&format!("{totals_sql}{plain}"))
            .bind(since)
            .bind(scope.api_key_id)
            .bind(scope.api_key_id)
            .bind(scope.user_id)
            .bind(scope.user_id)
            .fetch_one(&self.pool)
            .await?;
        let daily = sqlx::query(&format!(
            "SELECT date(created_at + ?, 'unixepoch') AS day, COUNT(*) AS requests, \
             COALESCE(SUM(provider = 'cloud'), 0) AS cloud, \
             COALESCE(SUM(status = 'ok' AND provider = 'local'), 0) AS completed_local, \
             COALESCE(SUM(status = 'ok' AND provider = 'cloud'), 0) AS completed_cloud \
             FROM requests WHERE created_at >= ? AND {plain} GROUP BY day ORDER BY day"
        ))
        .bind(offset)
        .bind(since)
        .bind(scope.api_key_id)
        .bind(scope.api_key_id)
        .bind(scope.user_id)
        .bind(scope.user_id)
        .fetch_all(&self.pool)
        .await?;
        let rules = sqlx::query(&format!(
            "SELECT COALESCE(rule, 'default') AS rule, COUNT(*) AS requests \
             FROM requests WHERE created_at >= ? AND status = 'ok' AND {plain} \
             GROUP BY rule ORDER BY requests DESC"
        ))
        .bind(since)
        .bind(scope.api_key_id)
        .bind(scope.api_key_id)
        .bind(scope.user_id)
        .bind(scope.user_id)
        .fetch_all(&self.pool)
        .await?;
        let feedback = sqlx::query(&format!(
            "SELECT COALESCE(SUM(rating = 1), 0) AS up, COALESCE(SUM(rating = -1), 0) AS down \
             FROM feedback JOIN requests ON requests.id = feedback.request_id \
             WHERE requests.created_at >= ? AND {}",
            scope_sql("requests.")
        ))
        .bind(since)
        .bind(scope.api_key_id)
        .bind(scope.api_key_id)
        .bind(scope.user_id)
        .bind(scope.user_id)
        .fetch_one(&self.pool)
        .await?;

        let mut result = row_to_map(&totals);
        let seconds = result
            .remove("generation_ms")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            / 1000.0;
        let completion = result
            .get("completion_tokens")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        result.insert(
            "tokens_per_second".into(),
            if seconds > 0.0 {
                json!(round1(completion / seconds))
            } else {
                Value::Null
            },
        );
        let baseline = result
            .get("baseline_cost_usd")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let cost = result
            .get("cost_usd")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        result.insert("savings_usd".into(), json!((baseline - cost).max(0.0)));
        result.insert("pricing".into(), self.pricing_notes(since, scope).await?);
        result.insert("days".into(), json!(days));
        result.insert(
            "daily".into(),
            Value::Array(daily.iter().map(|r| Value::Object(row_to_map(r))).collect()),
        );
        result.insert(
            "rules".into(),
            Value::Array(rules.iter().map(|r| Value::Object(row_to_map(r))).collect()),
        );
        result.insert("feedback".into(), Value::Object(row_to_map(&feedback)));
        Ok(result)
    }

    async fn pricing_notes(&self, since: f64, scope: Scope<'_>) -> Result<Value> {
        let plain = scope_sql("");
        let run = |sql: String| {
            let pool = self.pool.clone();
            async move {
                let rows = sqlx::query(&sql)
                    .bind(since)
                    .bind(scope.api_key_id)
                    .bind(scope.api_key_id)
                    .bind(scope.user_id)
                    .bind(scope.user_id)
                    .fetch_all(&pool)
                    .await?;
                Ok::<_, sqlx::Error>(Value::Array(
                    rows.iter().map(|r| Value::Object(row_to_map(r))).collect(),
                ))
            }
        };
        let unknown = run(format!(
            "SELECT price_model AS model, COUNT(*) AS requests FROM requests \
             WHERE created_at >= ? AND status = 'ok' AND price_source = 'unknown' \
             AND {plain} GROUP BY price_model ORDER BY requests DESC"
        ))
        .await?;
        let fuzzy = run(format!(
            "SELECT price_model AS model, price_match AS matched, COUNT(*) AS requests \
             FROM requests WHERE created_at >= ? AND status = 'ok' \
             AND price_source LIKE '%-fuzzy' AND {plain} \
             GROUP BY price_model, price_match ORDER BY requests DESC"
        ))
        .await?;
        let baseline = run(format!(
            "SELECT baseline_model AS model, COUNT(*) AS requests FROM requests \
             WHERE created_at >= ? AND status = 'ok' AND baseline_source = 'unknown' \
             AND {plain} GROUP BY baseline_model ORDER BY requests DESC"
        ))
        .await?;
        Ok(json!({"unknown": unknown, "fuzzy": fuzzy, "baseline_unknown": baseline}))
    }

    pub async fn price_usage(&self, days: i64) -> Result<Vec<Map<String, Value>>> {
        let since = now() - days as f64 * 86_400.0;
        let rows = sqlx::query(
            "SELECT price_model AS model, price_source, price_match, COUNT(*) AS requests \
             FROM requests WHERE created_at >= ? AND status = 'ok' \
             AND price_model IS NOT NULL AND provider = 'cloud' \
             GROUP BY price_model, price_source, price_match ORDER BY requests DESC",
        )
        .bind(since)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(row_to_map).collect())
    }

    pub async fn recent(
        &self,
        limit: i64,
        before: Option<f64>,
        scope: Scope<'_>,
    ) -> Result<Vec<Map<String, Value>>> {
        let mut query = format!(
            "SELECT requests.id, requests.created_at, requests.api_key_id, requests.user_id, \
             requests.status, requests.error, requests.provider, requests.provider_name, \
             requests.model, requests.rule, requests.analysis_source, requests.personal_data_types, \
             requests.redacted_values, requests.fallback_from, requests.prompt_tokens, \
             requests.completion_tokens, requests.analysis_ms, requests.generation_ms, requests.total_ms, \
             requests.cost_usd, requests.baseline_cost_usd, requests.price_source, \
             requests.price_model, requests.price_match, requests.baseline_source, \
             requests.baseline_model, requests.injection_signals, requests.output_redactions, \
             feedback.rating FROM requests \
             LEFT JOIN feedback ON feedback.request_id = requests.id WHERE {}",
            scope_sql("requests.")
        );
        if before.is_some() {
            query.push_str(" AND requests.created_at < ?");
        }
        query.push_str(" ORDER BY requests.created_at DESC LIMIT ?");
        let mut q = sqlx::query(&query)
            .bind(scope.api_key_id)
            .bind(scope.api_key_id)
            .bind(scope.user_id)
            .bind(scope.user_id);
        if let Some(before) = before {
            q = q.bind(before);
        }
        let rows = q.bind(limit).fetch_all(&self.pool).await?;
        Ok(rows
            .iter()
            .map(|row| {
                let mut item = row_to_map(row);
                let types = parse_list(item.get("personal_data_types"));
                let signals = parse_list(item.get("injection_signals"));
                item.insert("personal_data_types".into(), types);
                item.insert("injection_signals".into(), signals);
                item
            })
            .collect())
    }
}
