use anyhow::{Result, bail};
use serde_json::json;
use veilgate_core::id::random_base64url;
use veilgate_store::Store;
use veilgate_store::repo::users::{UserChanges, UserView};

use super::serve::load_settings;

async fn store() -> Result<Store> {
    let path = load_settings()?.usage_db_path;
    if path.is_empty() {
        bail!("USAGE_DB_PATH is empty, so there are no accounts.");
    }
    Ok(Store::open(&path).await?)
}

async fn user(store: &Store, username: &str) -> Result<UserView> {
    match store.get_user(username).await? {
        Some(user) => Ok(user),
        None => bail!("No account named {username:?}."),
    }
}

async fn audit(store: &Store, event: &str, user_id: &str) -> Result<()> {
    store
        .append_audit(
            event,
            None,
            &json!({"actor": "command_line", "user_id": user_id}),
        )
        .await?;
    Ok(())
}

pub async fn list_users() -> Result<()> {
    let store = store().await?;
    for usage in store.list_users().await? {
        let user = usage.user;
        let role = if user.is_admin { "admin" } else { "member" };
        let state = if user.disabled { " (disabled)" } else { "" };
        println!(
            "{:<32} {:<7} created {}{state}",
            user.username,
            role,
            date(user.created_at)
        );
    }
    Ok(())
}

fn date(seconds: f64) -> String {
    let days = (seconds / 86_400.0).floor() as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

pub async fn reset_password(username: &str, password: Option<String>) -> Result<()> {
    let store = store().await?;
    let user = user(&store, username).await?;
    let password = password.unwrap_or_else(|| random_base64url(12));
    if password.chars().count() < 8 {
        bail!("Use a password of at least 8 characters.");
    }
    store.change_password(&user.id, &password, None).await?;
    store
        .update_user(
            &user.id,
            &UserChanges {
                disabled: Some(false),
                ..UserChanges::default()
            },
        )
        .await?;
    audit(&store, "password_reset", &user.id).await?;
    println!("New password for {}: {password}", user.username);
    println!("Every session of this account was signed out.");
    Ok(())
}

pub async fn make_admin(username: &str) -> Result<()> {
    let store = store().await?;
    let user = user(&store, username).await?;
    store
        .update_user(
            &user.id,
            &UserChanges {
                is_admin: Some(true),
                disabled: Some(false),
                ..UserChanges::default()
            },
        )
        .await?;
    audit(&store, "account_updated", &user.id).await?;
    println!("{} is now an administrator.", user.username);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_civil_dates() {
        assert_eq!(date(0.0), "1970-01-01");
        assert_eq!(date(1_709_251_200.0), "2024-03-01");
    }

    #[test]
    fn tokens_are_urlsafe() {
        let token = random_base64url(12);
        assert_eq!(token.len(), 16);
        assert!(
            token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
    }
}
