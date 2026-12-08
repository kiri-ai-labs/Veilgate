use serde::Serialize;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;
use veilgate_core::id::random_base64url;

use super::now;
use crate::error::Result;
use crate::pool::Store;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShareMeta {
    pub id: String,
    pub conversation_id: String,
    pub visibility: String,
    pub created_at: f64,
    pub updated_at: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShareRecord {
    pub id: String,
    pub owner_id: String,
    pub conversation_id: String,
    pub visibility: String,
    pub data: Vec<u8>,
    pub created_at: f64,
    pub updated_at: f64,
    pub owner: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SharedChatRow {
    pub id: String,
    pub owner_id: String,
    pub data: Vec<u8>,
    pub updated_at: f64,
    pub owner: String,
    pub members: Vec<String>,
}

fn share_meta(row: &SqliteRow) -> Result<ShareMeta> {
    Ok(ShareMeta {
        id: row.try_get("id")?,
        conversation_id: row.try_get("conversation_id")?,
        visibility: row.try_get("visibility")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

impl Store {
    pub async fn save_share(
        &self,
        owner_id: &str,
        conversation_id: &str,
        visibility: &str,
        data: &[u8],
    ) -> Result<ShareMeta> {
        let when = now();
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO shares (id, owner_id, conversation_id, visibility, data, \
             created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (owner_id, conversation_id) DO UPDATE SET \
             visibility = excluded.visibility, data = excluded.data, \
             updated_at = excluded.updated_at",
        )
        .bind(format!("shr_{}", random_base64url(12)))
        .bind(owner_id)
        .bind(conversation_id)
        .bind(visibility)
        .bind(data)
        .bind(when)
        .bind(when)
        .execute(&mut *tx)
        .await?;
        let row = sqlx::query(
            "SELECT id, conversation_id, visibility, created_at, updated_at \
             FROM shares WHERE owner_id = ? AND conversation_id = ?",
        )
        .bind(owner_id)
        .bind(conversation_id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        share_meta(&row)
    }

    pub async fn get_share(&self, share_id: &str) -> Result<Option<ShareRecord>> {
        let row = sqlx::query(
            "SELECT shares.*, users.username AS owner FROM shares \
             JOIN users ON users.id = shares.owner_id \
             WHERE shares.id = ? AND users.disabled = 0",
        )
        .bind(share_id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            Ok(ShareRecord {
                id: row.try_get("id")?,
                owner_id: row.try_get("owner_id")?,
                conversation_id: row.try_get("conversation_id")?,
                visibility: row.try_get("visibility")?,
                data: row.try_get("data")?,
                created_at: row.try_get("created_at")?,
                updated_at: row.try_get("updated_at")?,
                owner: row.try_get("owner")?,
            })
        })
        .transpose()
    }

    pub async fn list_shares(&self, owner_id: &str) -> Result<Vec<ShareMeta>> {
        let rows = sqlx::query(
            "SELECT id, conversation_id, visibility, created_at, updated_at \
             FROM shares WHERE owner_id = ? ORDER BY updated_at DESC",
        )
        .bind(owner_id)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(share_meta).collect()
    }

    pub async fn delete_share(&self, share_id: &str, owner_id: &str) -> Result<bool> {
        let result = sqlx::query("DELETE FROM shares WHERE id = ? AND owner_id = ?")
            .bind(share_id)
            .bind(owner_id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn create_shared_chat(
        &self,
        chat_id: &str,
        owner_id: &str,
        data: &[u8],
        member_ids: &[String],
    ) -> Result<()> {
        let when = now();
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO shared_chats (id, owner_id, data, size, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(chat_id)
        .bind(owner_id)
        .bind(data)
        .bind(data.len() as i64)
        .bind(when)
        .bind(when)
        .execute(&mut *tx)
        .await?;
        let mut seen: Vec<&str> = Vec::new();
        for id in std::iter::once(owner_id).chain(member_ids.iter().map(String::as_str)) {
            if seen.contains(&id) {
                continue;
            }
            seen.push(id);
            sqlx::query(
                "INSERT OR IGNORE INTO shared_chat_members (chat_id, user_id, added_at) \
                 VALUES (?, ?, ?)",
            )
            .bind(chat_id)
            .bind(id)
            .bind(when)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn shared_chats_for(
        &self,
        user_id: &str,
        since: Option<f64>,
    ) -> Result<(Vec<SharedChatRow>, Vec<String>)> {
        let rows = sqlx::query(
            "SELECT chat.id, chat.owner_id, chat.data, chat.updated_at, \
             owner.username AS owner FROM shared_chats AS chat \
             JOIN shared_chat_members AS me ON me.chat_id = chat.id \
             JOIN users AS owner ON owner.id = chat.owner_id \
             WHERE me.user_id = ? AND (? IS NULL OR chat.updated_at > ?)",
        )
        .bind(user_id)
        .bind(since)
        .bind(since)
        .fetch_all(&self.pool)
        .await?;
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT chat_id FROM shared_chat_members WHERE user_id = ?")
                .bind(user_id)
                .fetch_all(&self.pool)
                .await?;
        let mut chats = Vec::new();
        for row in &rows {
            let id: String = row.try_get("id")?;
            let owner_id: String = row.try_get("owner_id")?;
            let members: Vec<String> = sqlx::query_scalar(
                "SELECT users.username FROM shared_chat_members AS m \
                 JOIN users ON users.id = m.user_id WHERE m.chat_id = ? \
                 ORDER BY m.user_id != ?, m.added_at, users.username",
            )
            .bind(&id)
            .bind(&owner_id)
            .fetch_all(&self.pool)
            .await?;
            chats.push(SharedChatRow {
                id,
                owner_id,
                data: row.try_get("data")?,
                updated_at: row.try_get("updated_at")?,
                owner: row.try_get("owner")?,
                members,
            });
        }
        Ok((chats, ids))
    }

    pub async fn update_shared_chat(
        &self,
        chat_id: &str,
        user_id: &str,
        merge: impl FnOnce(Vec<u8>) -> Vec<u8>,
    ) -> Result<Option<f64>> {
        let when = now();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = sqlx::query(
            "SELECT chat.data FROM shared_chats AS chat JOIN shared_chat_members \
             AS m ON m.chat_id = chat.id WHERE chat.id = ? AND m.user_id = ?",
        )
        .bind(chat_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else { return Ok(None) };
        let data = merge(row.try_get("data")?);
        sqlx::query("UPDATE shared_chats SET data = ?, size = ?, updated_at = ? WHERE id = ?")
            .bind(&data)
            .bind(data.len() as i64)
            .bind(when)
            .bind(chat_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some(when))
    }

    pub async fn is_shared_chat(&self, chat_id: &str) -> Result<bool> {
        Ok(sqlx::query("SELECT 1 FROM shared_chats WHERE id = ?")
            .bind(chat_id)
            .fetch_optional(&self.pool)
            .await?
            .is_some())
    }

    pub async fn change_shared_chat_members(
        &self,
        chat_id: &str,
        owner_id: &str,
        add: &[String],
        remove: &[String],
    ) -> Result<bool> {
        let when = now();
        let mut tx = self.pool.begin().await?;
        let owned = sqlx::query("SELECT 1 FROM shared_chats WHERE id = ? AND owner_id = ?")
            .bind(chat_id)
            .bind(owner_id)
            .fetch_optional(&mut *tx)
            .await?;
        if owned.is_none() {
            return Ok(false);
        }
        for id in add {
            sqlx::query(
                "INSERT OR IGNORE INTO shared_chat_members (chat_id, user_id, added_at) \
                 VALUES (?, ?, ?)",
            )
            .bind(chat_id)
            .bind(id)
            .bind(when)
            .execute(&mut *tx)
            .await?;
        }
        for id in remove.iter().filter(|id| id.as_str() != owner_id) {
            sqlx::query("DELETE FROM shared_chat_members WHERE chat_id = ? AND user_id = ?")
                .bind(chat_id)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("UPDATE shared_chats SET updated_at = ? WHERE id = ?")
            .bind(when)
            .bind(chat_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn leave_shared_chat(&self, chat_id: &str, user_id: &str) -> Result<&'static str> {
        let mut tx = self.pool.begin().await?;
        let deleted = sqlx::query("DELETE FROM shared_chats WHERE id = ? AND owner_id = ?")
            .bind(chat_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if deleted > 0 {
            tx.commit().await?;
            return Ok("deleted");
        }
        let left = sqlx::query("DELETE FROM shared_chat_members WHERE chat_id = ? AND user_id = ?")
            .bind(chat_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if left > 0 {
            sqlx::query("UPDATE shared_chats SET updated_at = ? WHERE id = ?")
                .bind(now())
                .bind(chat_id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(if left > 0 { "left" } else { "" })
    }
}
