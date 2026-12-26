use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};

use crate::error::Result;

const ADDED_COLUMNS: &[(&str, &[(&str, &str)])] = &[
    (
        "requests",
        &[
            ("price_source", "TEXT"),
            ("price_model", "TEXT"),
            ("price_match", "TEXT"),
            ("baseline_source", "TEXT"),
            ("baseline_model", "TEXT"),
            ("injection_signals", "TEXT NOT NULL DEFAULT '[]'"),
            ("output_redactions", "INTEGER NOT NULL DEFAULT 0"),
            ("user_id", "TEXT"),
            ("replaced", "INTEGER NOT NULL DEFAULT 0"),
            ("first_text_ms", "REAL"),
            ("context_chars", "INTEGER NOT NULL DEFAULT 0"),
            ("truncated", "INTEGER NOT NULL DEFAULT 0"),
        ],
    ),
    (
        "users",
        &[
            ("avatar", "TEXT"),
            ("disabled", "INTEGER NOT NULL DEFAULT 0"),
            ("monthly_budget_usd", "REAL"),
            ("oidc_subject", "TEXT"),
            ("email", "TEXT"),
            ("instructions", "TEXT"),
            ("redact_off", "TEXT"),
        ],
    ),
    ("api_keys", &[("redact_off", "TEXT")]),
];

#[derive(Clone, Debug)]
pub struct Store {
    pub(crate) pool: SqlitePool,
}

impl Store {
    #[doc(hidden)]
    pub async fn dump_text(&self) -> Vec<String> {
        use sqlx::{Column, Row, TypeInfo};
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();
        let mut out = Vec::new();
        for table in tables {
            let rows = sqlx::query(&format!("SELECT * FROM \"{table}\""))
                .fetch_all(&self.pool)
                .await
                .unwrap_or_default();
            for row in rows {
                for (i, column) in row.columns().iter().enumerate() {
                    let text = match column.type_info().name() {
                        "BLOB" => row
                            .try_get::<Vec<u8>, _>(i)
                            .map(|b| String::from_utf8_lossy(&b).into_owned())
                            .unwrap_or_default(),
                        _ => row.try_get::<String, _>(i).unwrap_or_default(),
                    };
                    out.push(text);
                }
            }
        }
        out
    }

    #[doc(hidden)]
    pub async fn raw_exec(&self, sql: &str, blob: Option<&[u8]>) {
        let mut query = sqlx::query(sql);
        if let Some(blob) = blob {
            query = query.bind(blob.to_vec());
        }
        query.execute(&self.pool).await.expect("raw statement");
    }

    #[doc(hidden)]
    pub async fn raw_count(&self, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT COUNT(*) FROM \"{table}\""))
            .fetch_one(&self.pool)
            .await
            .unwrap_or(-1)
    }

    pub async fn open(path: &str) -> Result<Self> {
        let in_memory = path == ":memory:";
        let options = if in_memory {
            SqliteConnectOptions::from_str("sqlite::memory:")?
        } else {
            if let Some(parent) = Path::new(path).parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
        }
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(30));
        let pool = SqlitePoolOptions::new()
            .max_connections(if in_memory { 1 } else { 8 })
            .min_connections(if in_memory { 1 } else { 0 })
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(options)
            .await?;
        let store = Self { pool };
        store.migrate().await?;
        crate::repo::users::warm_up_password_hashing();
        Ok(store)
    }

    pub async fn memory() -> Result<Self> {
        Self::open(":memory:").await
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    async fn migrate(&self) -> Result<()> {
        sqlx::migrate!("./migrations").run(&self.pool).await?;
        for (table, columns) in ADDED_COLUMNS {
            let rows = sqlx::query(&format!("PRAGMA table_info({table})"))
                .fetch_all(&self.pool)
                .await?;
            let existing: Vec<String> = rows.iter().map(|row| row.get("name")).collect();
            for (name, definition) in *columns {
                if !existing.iter().any(|column| column == name) {
                    sqlx::query(&format!(
                        "ALTER TABLE {table} ADD COLUMN {name} {definition}"
                    ))
                    .execute(&self.pool)
                    .await?;
                }
            }
        }
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS requests_user_created_at ON requests (user_id, created_at)",
        )
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "CREATE UNIQUE INDEX IF NOT EXISTS users_oidc_subject \
             ON users (oidc_subject) WHERE oidc_subject IS NOT NULL",
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
