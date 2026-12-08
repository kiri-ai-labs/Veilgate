use std::sync::OnceLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rand::RngCore;
use serde::Serialize;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;
use veilgate_core::id::{random_base64url, random_hex};

use super::{key_hash, month_start, now};
use crate::error::{Result, StoreError};
use crate::pool::Store;

pub const NO_PASSWORD: &str = "!";

const SCRYPT_N: u32 = 1 << 14;
const SCRYPT_R: u32 = 8;
const SCRYPT_P: u32 = 1;
const SCRYPT_DKLEN: usize = 64;

pub fn hash_password(password: &str) -> String {
    let mut salt = [0u8; 16];
    rand::rng().fill_bytes(&mut salt);
    let digest = derive(
        password.as_bytes(),
        &salt,
        SCRYPT_N,
        SCRYPT_R,
        SCRYPT_P,
        SCRYPT_DKLEN,
    )
    .unwrap_or_default();
    format!(
        "scrypt${SCRYPT_N}${SCRYPT_R}${SCRYPT_P}${}${}",
        STANDARD.encode(salt),
        STANDARD.encode(digest)
    )
}

fn derive(password: &[u8], salt: &[u8], n: u32, r: u32, p: u32, len: usize) -> Option<Vec<u8>> {
    if n < 2 || !n.is_power_of_two() {
        return None;
    }
    let params = scrypt::Params::new(n.trailing_zeros() as u8, r, p, len).ok()?;
    let mut out = vec![0u8; len];
    scrypt::scrypt(password, salt, &params, &mut out).ok()?;
    Some(out)
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    let [scheme, n, r, p, salt, digest] = parts[..] else {
        return false;
    };
    if scheme != "scrypt" {
        return false;
    }
    let (Ok(n), Ok(r), Ok(p), Ok(salt), Ok(expected)) = (
        n.parse::<u32>(),
        r.parse::<u32>(),
        p.parse::<u32>(),
        STANDARD.decode(salt),
        STANDARD.decode(digest),
    ) else {
        return false;
    };
    if expected.is_empty() {
        return false;
    }
    match derive(password.as_bytes(), &salt, n, r, p, expected.len()) {
        Some(actual) => constant_time_eq(&actual, &expected),
        None => false,
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn dummy_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| hash_password(&random_base64url(16)))
}

pub(crate) fn warm_up_password_hashing() {
    dummy_hash();
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UserView {
    pub id: String,
    pub username: String,
    pub is_admin: bool,
    pub created_at: f64,
    pub last_login_at: Option<f64>,
    pub avatar: Option<String>,
    pub disabled: bool,
    pub monthly_budget_usd: Option<f64>,
    pub email: Option<String>,
    pub sso: bool,
    pub has_password: bool,
    pub redact_off: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UserUsage {
    #[serde(flatten)]
    pub user: UserView,
    pub month_requests: i64,
    pub month_cost_usd: f64,
    pub month_cloud: i64,
}

fn user_view(row: &SqliteRow) -> Result<UserView> {
    let password_hash: Option<String> = row.try_get("password_hash").ok();
    let redact_off: Option<String> = row.try_get("redact_off").ok().flatten();
    Ok(UserView {
        id: row.try_get("id")?,
        username: row.try_get("username")?,
        is_admin: row.try_get::<i64, _>("is_admin")? != 0,
        created_at: row.try_get("created_at")?,
        last_login_at: row.try_get("last_login_at")?,
        avatar: row.try_get("avatar").ok().flatten(),
        disabled: row
            .try_get::<Option<i64>, _>("disabled")
            .ok()
            .flatten()
            .unwrap_or(0)
            != 0,
        monthly_budget_usd: row.try_get("monthly_budget_usd").ok().flatten(),
        email: row.try_get("email").ok().flatten(),
        sso: row
            .try_get::<Option<String>, _>("oidc_subject")
            .ok()
            .flatten()
            .is_some_and(|s| !s.is_empty()),
        has_password: password_hash.as_deref().unwrap_or(NO_PASSWORD) != NO_PASSWORD,
        redact_off: redact_off
            .filter(|text| !text.is_empty())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default(),
    })
}

#[derive(Debug, Clone, Default)]
pub struct UserChanges {
    pub is_admin: Option<bool>,
    pub disabled: Option<bool>,
    pub monthly_budget_usd: Option<Option<f64>>,
}

impl Store {
    pub async fn has_users(&self) -> Result<bool> {
        Ok(sqlx::query("SELECT 1 FROM users LIMIT 1")
            .fetch_optional(&self.pool)
            .await?
            .is_some())
    }

    pub async fn create_user(&self, username: &str, password: &str) -> Result<UserView> {
        let password = password.to_string();
        let password_hash = tokio::task::spawn_blocking(move || hash_password(&password))
            .await
            .map_err(|e| StoreError::Io(std::io::Error::other(e)))?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let first = sqlx::query("SELECT 1 FROM users LIMIT 1")
            .fetch_optional(&mut *tx)
            .await?
            .is_none();
        let id = format!("usr_{}", random_hex(8));
        let created_at = now();
        let inserted = sqlx::query(
            "INSERT INTO users (id, username, password_hash, is_admin, created_at) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(username)
        .bind(&password_hash)
        .bind(i64::from(first))
        .bind(created_at)
        .execute(&mut *tx)
        .await;
        match inserted {
            Ok(_) => {}
            Err(sqlx::Error::Database(db)) if db.is_unique_violation() => {
                return Err(StoreError::UsernameTaken(username.to_string()));
            }
            Err(other) => return Err(other.into()),
        }
        tx.commit().await?;
        Ok(UserView {
            id,
            username: username.to_string(),
            is_admin: first,
            created_at,
            last_login_at: None,
            avatar: None,
            disabled: false,
            monthly_budget_usd: None,
            email: None,
            sso: false,
            has_password: true,
            redact_off: Vec::new(),
        })
    }

    pub async fn verify_login(&self, username: &str, password: &str) -> Result<Option<UserView>> {
        let row = sqlx::query("SELECT * FROM users WHERE username = ?")
            .bind(username)
            .fetch_optional(&self.pool)
            .await?;
        let password = password.to_string();
        let stored = row
            .as_ref()
            .and_then(|r| r.try_get::<String, _>("password_hash").ok());
        let matches = tokio::task::spawn_blocking(move || match stored {
            Some(hash) => verify_password(&password, &hash),
            None => {
                verify_password(&password, dummy_hash());
                false
            }
        })
        .await
        .map_err(|e| StoreError::Io(std::io::Error::other(e)))?;
        let Some(row) = row else { return Ok(None) };
        if !matches {
            return Ok(None);
        }
        let disabled = row.try_get::<Option<i64>, _>("disabled")?.unwrap_or(0) != 0;
        if disabled {
            return Err(StoreError::AccountDisabled(row.try_get("username")?));
        }
        let when = now();
        let id: String = row.try_get("id")?;
        sqlx::query("UPDATE users SET last_login_at = ? WHERE id = ?")
            .bind(when)
            .bind(&id)
            .execute(&self.pool)
            .await?;
        let mut view = user_view(&row)?;
        view.last_login_at = Some(when);
        Ok(Some(view))
    }

    pub async fn create_session(&self, user_id: &str, ttl_seconds: f64) -> Result<(String, f64)> {
        let token = format!("ugs_{}", random_base64url(32));
        let created = now();
        let expires_at = created + ttl_seconds;
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
            .bind(created)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO sessions (token_hash, user_id, created_at, expires_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(key_hash(&token))
        .bind(user_id)
        .bind(created)
        .bind(expires_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok((token, expires_at))
    }

    pub async fn find_session(&self, token: &str) -> Result<Option<UserView>> {
        let row = sqlx::query(
            "SELECT users.* FROM sessions JOIN users ON users.id = sessions.user_id \
             WHERE sessions.token_hash = ? AND sessions.expires_at > ? AND users.disabled = 0",
        )
        .bind(key_hash(token))
        .bind(now())
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(user_view).transpose()
    }

    pub async fn delete_session(&self, token: &str) -> Result<()> {
        sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(key_hash(token))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_avatar(
        &self,
        user_id: &str,
        avatar: Option<&str>,
    ) -> Result<Option<UserView>> {
        sqlx::query("UPDATE users SET avatar = ? WHERE id = ?")
            .bind(avatar)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        self.user_row(user_id).await
    }

    async fn user_row(&self, user_id: &str) -> Result<Option<UserView>> {
        let row = sqlx::query("SELECT * FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(user_view).transpose()
    }

    pub async fn get_instructions(&self, user_id: &str) -> Result<String> {
        let row: Option<Option<String>> =
            sqlx::query_scalar("SELECT instructions FROM users WHERE id = ?")
                .bind(user_id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.flatten().unwrap_or_default())
    }

    pub async fn set_instructions(&self, user_id: &str, instructions: &str) -> Result<()> {
        sqlx::query("UPDATE users SET instructions = ? WHERE id = ?")
            .bind((!instructions.is_empty()).then_some(instructions))
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_redact_off(
        &self,
        user_id: Option<&str>,
        key_id: Option<&str>,
        off: &[String],
    ) -> Result<bool> {
        let (table, ident) = match user_id {
            Some(id) if !id.is_empty() => ("users", id),
            _ => ("api_keys", key_id.unwrap_or("")),
        };
        let mut sorted: Vec<&String> = off.iter().collect();
        sorted.sort();
        sorted.dedup();
        let value = (!off.is_empty()).then(|| serde_json::to_string(&sorted).unwrap_or_default());
        let result = sqlx::query(&format!("UPDATE {table} SET redact_off = ? WHERE id = ?"))
            .bind(value)
            .bind(ident)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn change_password(
        &self,
        user_id: &str,
        password: &str,
        keep_session: Option<&str>,
    ) -> Result<()> {
        let password = password.to_string();
        let hash = tokio::task::spawn_blocking(move || hash_password(&password))
            .await
            .map_err(|e| StoreError::Io(std::io::Error::other(e)))?;
        self.set_password_hash(user_id, &hash, keep_session).await
    }

    pub async fn set_password(&self, user_id: &str, password: &str) -> Result<()> {
        self.change_password(user_id, password, None).await
    }

    async fn set_password_hash(
        &self,
        user_id: &str,
        hash: &str,
        keep_session: Option<&str>,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
            .bind(hash)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM sessions WHERE user_id = ? AND token_hash != ?")
            .bind(user_id)
            .bind(keep_session.map(key_hash).unwrap_or_default())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn get_user(&self, user_id: &str) -> Result<Option<UserView>> {
        let row = sqlx::query("SELECT * FROM users WHERE id = ? OR username = ?")
            .bind(user_id)
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(user_view).transpose()
    }

    pub async fn list_users(&self) -> Result<Vec<UserUsage>> {
        let rows = sqlx::query(
            "SELECT users.*, COUNT(requests.id) AS month_requests, \
             CAST(COALESCE(SUM(requests.cost_usd), 0) AS REAL) AS month_cost_usd, \
             COALESCE(SUM(requests.provider = 'cloud'), 0) AS month_cloud \
             FROM users LEFT JOIN requests \
               ON requests.user_id = users.id AND requests.created_at >= ? \
             GROUP BY users.id \
             ORDER BY month_cost_usd DESC, month_requests DESC, users.created_at",
        )
        .bind(month_start())
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(UserUsage {
                    user: user_view(row)?,
                    month_requests: row.try_get("month_requests")?,
                    month_cost_usd: row.try_get("month_cost_usd")?,
                    month_cloud: row.try_get("month_cloud")?,
                })
            })
            .collect()
    }

    pub async fn update_user(&self, user_id: &str, changes: &UserChanges) -> Result<UserView> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let mut assignments = Vec::new();
        if changes.is_admin.is_some() {
            assignments.push("is_admin = ?");
        }
        if changes.disabled.is_some() {
            assignments.push("disabled = ?");
        }
        if changes.monthly_budget_usd.is_some() {
            assignments.push("monthly_budget_usd = ?");
        }
        if !assignments.is_empty() {
            let sql = format!("UPDATE users SET {} WHERE id = ?", assignments.join(", "));
            let mut query = sqlx::query(&sql);
            if let Some(value) = changes.is_admin {
                query = query.bind(i64::from(value));
            }
            if let Some(value) = changes.disabled {
                query = query.bind(i64::from(value));
            }
            if let Some(value) = changes.monthly_budget_usd {
                query = query.bind(value);
            }
            let updated = query.bind(user_id).execute(&mut *tx).await?.rows_affected();
            if updated == 0 {
                return Err(StoreError::UnknownUser(user_id.to_string()));
            }
            let admins: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM users WHERE is_admin = 1 AND disabled = 0",
            )
            .fetch_one(&mut *tx)
            .await?;
            if admins == 0 {
                return Err(StoreError::LastAdministrator(user_id.to_string()));
            }
            if changes.disabled == Some(true) {
                sqlx::query("DELETE FROM sessions WHERE user_id = ?")
                    .bind(user_id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        let row = sqlx::query("SELECT * FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await?;
        let view = row
            .as_ref()
            .map(user_view)
            .transpose()?
            .ok_or_else(|| StoreError::UnknownUser(user_id.to_string()))?;
        tx.commit().await?;
        Ok(view)
    }

    pub async fn sso_user(
        &self,
        subject: &str,
        email: Option<&str>,
        name_hint: &str,
        create: bool,
    ) -> Result<Option<UserView>> {
        let when = now();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = sqlx::query("SELECT * FROM users WHERE oidc_subject = ?")
            .bind(subject)
            .fetch_optional(&mut *tx)
            .await?;
        if let Some(row) = row {
            if row.try_get::<Option<i64>, _>("disabled")?.unwrap_or(0) != 0 {
                return Err(StoreError::AccountDisabled(row.try_get("username")?));
            }
            let id: String = row.try_get("id")?;
            sqlx::query(
                "UPDATE users SET last_login_at = ?, email = COALESCE(?, email) WHERE id = ?",
            )
            .bind(when)
            .bind(email)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            let mut view = user_view(&row)?;
            view.last_login_at = Some(when);
            return Ok(Some(view));
        }
        if !create {
            return Ok(None);
        }
        let first = sqlx::query("SELECT 1 FROM users LIMIT 1")
            .fetch_optional(&mut *tx)
            .await?
            .is_none();
        let mut username = name_hint.to_string();
        for attempt in 2..1000 {
            let taken = sqlx::query("SELECT 1 FROM users WHERE username = ?")
                .bind(&username)
                .fetch_optional(&mut *tx)
                .await?;
            if taken.is_none() {
                break;
            }
            username = format!("{name_hint}-{attempt}");
        }
        let id = format!("usr_{}", random_hex(8));
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, is_admin, created_at, \
             last_login_at, oidc_subject, email) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&username)
        .bind(NO_PASSWORD)
        .bind(i64::from(first))
        .bind(when)
        .bind(when)
        .bind(subject)
        .bind(email)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(UserView {
            id,
            username,
            is_admin: first,
            created_at: when,
            last_login_at: Some(when),
            avatar: None,
            disabled: false,
            monthly_budget_usd: None,
            email: email.map(str::to_string),
            sso: true,
            has_password: false,
            redact_off: Vec::new(),
        }))
    }

    pub async fn link_sso(
        &self,
        user_id: &str,
        subject: &str,
        email: Option<&str>,
    ) -> Result<UserView> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let other: Option<String> =
            sqlx::query_scalar("SELECT username FROM users WHERE oidc_subject = ? AND id != ?")
                .bind(subject)
                .bind(user_id)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(other) = other {
            return Err(StoreError::IdentityTaken(other));
        }
        let updated = sqlx::query(
            "UPDATE users SET oidc_subject = ?, email = COALESCE(?, email) WHERE id = ?",
        )
        .bind(subject)
        .bind(email)
        .bind(user_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        let row = sqlx::query("SELECT * FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        match row {
            Some(row) if updated > 0 => user_view(&row),
            _ => Err(StoreError::UnknownUser(user_id.to_string())),
        }
    }

    pub async fn unlink_sso(&self, user_id: &str) -> Result<UserView> {
        sqlx::query("UPDATE users SET oidc_subject = NULL WHERE id = ?")
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        self.user_row(user_id)
            .await?
            .ok_or_else(|| StoreError::UnknownUser(user_id.to_string()))
    }

    pub async fn delete_user(&self, user_id: &str) -> Result<bool> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(
            "DELETE FROM feedback WHERE request_id IN \
             (SELECT id FROM requests WHERE user_id = ?)",
        )
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
        for sql in [
            "DELETE FROM requests WHERE user_id = ?",
            "DELETE FROM sessions WHERE user_id = ?",
            "DELETE FROM conversations WHERE user_id = ?",
        ] {
            sqlx::query(sql).bind(user_id).execute(&mut *tx).await?;
        }
        let deleted = sqlx::query("DELETE FROM users WHERE id = ?")
            .bind(user_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if deleted > 0 {
            sqlx::query(
                "UPDATE users SET is_admin = 1 WHERE id = \
                 (SELECT id FROM users WHERE disabled = 0 ORDER BY created_at LIMIT 1) \
                 AND NOT EXISTS (SELECT 1 FROM users WHERE is_admin = 1 AND disabled = 0)",
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(deleted > 0)
    }

    pub async fn find_usernames(
        &self,
        usernames: &[String],
    ) -> Result<std::collections::HashMap<String, String>> {
        let mut found = std::collections::HashMap::new();
        for name in usernames {
            let id: Option<String> =
                sqlx::query_scalar("SELECT id FROM users WHERE username = ? AND disabled = 0")
                    .bind(name)
                    .fetch_optional(&self.pool)
                    .await?;
            if let Some(id) = id {
                found.insert(name.clone(), id);
            }
        }
        Ok(found)
    }
}
