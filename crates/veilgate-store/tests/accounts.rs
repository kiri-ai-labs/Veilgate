use veilgate_store::repo::conversations::ConversationSave;
use veilgate_store::repo::users::{UserChanges, hash_password, verify_password};
use veilgate_store::{Store, StoreError};

const PASSWORD: &str = "correct horse";

#[tokio::test]
async fn sessions_expire() {
    let store = Store::memory().await.unwrap();
    let user = store.create_user("alice", PASSWORD).await.unwrap();
    let (token, _) = store.create_session(&user.id, -1.0).await.unwrap();
    assert!(store.find_session(&token).await.unwrap().is_none());
}

#[test]
fn passwords_are_salted_hashes() {
    let (first, second) = (hash_password(PASSWORD), hash_password(PASSWORD));
    assert_ne!(first, second);
    assert!(!first.contains(PASSWORD));
    assert!(verify_password(PASSWORD, &first));
    assert!(!verify_password("wrong", &first));
    assert!(!verify_password(PASSWORD, "garbage"));
}

#[tokio::test]
async fn existing_database_gains_the_avatar_column() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    {
        use sqlx::Connection;
        let url = format!("sqlite://{}?mode=rwc", path.display());
        let mut old = sqlx::SqliteConnection::connect(&url).await.unwrap();
        sqlx::query(
            "CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT NOT NULL UNIQUE COLLATE NOCASE, \
             password_hash TEXT NOT NULL, is_admin INTEGER NOT NULL DEFAULT 0, \
             created_at REAL NOT NULL, last_login_at REAL)",
        )
        .execute(&mut old)
        .await
        .unwrap();
        old.close().await.unwrap();
    }
    let store = Store::open(path.to_str().unwrap()).await.unwrap();
    let user = store.create_user("alice", PASSWORD).await.unwrap();
    let png = "data:image/png;base64,iVBORw0KGgo=";
    let updated = store
        .set_avatar(&user.id, Some(png))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.avatar.as_deref(), Some(png));
    assert!(
        store
            .set_avatar(&user.id, None)
            .await
            .unwrap()
            .unwrap()
            .avatar
            .is_none()
    );
}

#[tokio::test]
async fn first_account_is_admin_and_names_are_unique() {
    let store = Store::memory().await.unwrap();
    assert!(!store.has_users().await.unwrap());
    let alice = store.create_user("alice", PASSWORD).await.unwrap();
    let bob = store.create_user("bob", PASSWORD).await.unwrap();
    assert!(alice.is_admin && !bob.is_admin);
    assert!(store.has_users().await.unwrap());
    assert!(matches!(
        store.create_user("Alice", PASSWORD).await,
        Err(StoreError::UsernameTaken(_))
    ));
}

#[tokio::test]
async fn login_logout_and_wrong_password() {
    let store = Store::memory().await.unwrap();
    store.create_user("alice", PASSWORD).await.unwrap();
    assert!(
        store
            .verify_login("alice", "wrong password")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .verify_login("nobody", PASSWORD)
            .await
            .unwrap()
            .is_none()
    );
    let user = store
        .verify_login("ALICE", PASSWORD)
        .await
        .unwrap()
        .unwrap();
    assert!(user.last_login_at.is_some());
    let (token, _) = store.create_session(&user.id, 3600.0).await.unwrap();
    assert!(token.starts_with("ugs_"));
    assert_eq!(
        store.find_session(&token).await.unwrap().unwrap().username,
        "alice"
    );
    store.delete_session(&token).await.unwrap();
    assert!(store.find_session(&token).await.unwrap().is_none());
}

#[tokio::test]
async fn change_password_signs_out_other_sessions() {
    let store = Store::memory().await.unwrap();
    let user = store.create_user("bob", PASSWORD).await.unwrap();
    let (mine, _) = store.create_session(&user.id, 3600.0).await.unwrap();
    let (other, _) = store.create_session(&user.id, 3600.0).await.unwrap();
    store
        .change_password(&user.id, "new password 1", Some(&mine))
        .await
        .unwrap();
    assert!(store.find_session(&mine).await.unwrap().is_some());
    assert!(store.find_session(&other).await.unwrap().is_none());
    assert!(store.verify_login("bob", PASSWORD).await.unwrap().is_none());
    assert!(
        store
            .verify_login("bob", "new password 1")
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn disabled_accounts_cannot_sign_in_and_lose_their_sessions() {
    let store = Store::memory().await.unwrap();
    store.create_user("alice", PASSWORD).await.unwrap();
    let bob = store.create_user("bob", PASSWORD).await.unwrap();
    let (token, _) = store.create_session(&bob.id, 3600.0).await.unwrap();
    let changes = UserChanges {
        disabled: Some(true),
        ..UserChanges::default()
    };
    store.update_user(&bob.id, &changes).await.unwrap();
    assert!(store.find_session(&token).await.unwrap().is_none());
    assert!(matches!(
        store.verify_login("bob", PASSWORD).await,
        Err(StoreError::AccountDisabled(_))
    ));
    let enable = UserChanges {
        disabled: Some(false),
        ..UserChanges::default()
    };
    store.update_user(&bob.id, &enable).await.unwrap();
    assert!(store.verify_login("bob", PASSWORD).await.unwrap().is_some());
}

#[tokio::test]
async fn the_last_administrator_cannot_be_removed() {
    let store = Store::memory().await.unwrap();
    let alice = store.create_user("alice", PASSWORD).await.unwrap();
    let bob = store.create_user("bob", PASSWORD).await.unwrap();
    let demote = UserChanges {
        is_admin: Some(false),
        ..UserChanges::default()
    };
    assert!(matches!(
        store.update_user(&alice.id, &demote).await,
        Err(StoreError::LastAdministrator(_))
    ));
    assert!(store.get_user(&alice.id).await.unwrap().unwrap().is_admin);
    let promote = UserChanges {
        is_admin: Some(true),
        ..UserChanges::default()
    };
    assert!(store.update_user(&bob.id, &promote).await.unwrap().is_admin);
    assert!(
        !store
            .update_user(&alice.id, &demote)
            .await
            .unwrap()
            .is_admin
    );
    let disable = UserChanges {
        disabled: Some(true),
        ..UserChanges::default()
    };
    assert!(matches!(
        store.update_user(&bob.id, &disable).await,
        Err(StoreError::LastAdministrator(_))
    ));
    assert!(matches!(
        store.update_user("usr_missing", &disable).await,
        Err(StoreError::UnknownUser(_))
    ));
}

#[tokio::test]
async fn user_budget_is_saved_and_cleared() {
    let store = Store::memory().await.unwrap();
    store.create_user("alice", PASSWORD).await.unwrap();
    let bob = store.create_user("bob", PASSWORD).await.unwrap();
    let set = UserChanges {
        monthly_budget_usd: Some(Some(0.0)),
        ..UserChanges::default()
    };
    assert_eq!(
        store
            .update_user(&bob.id, &set)
            .await
            .unwrap()
            .monthly_budget_usd,
        Some(0.0)
    );
    let clear = UserChanges {
        monthly_budget_usd: Some(None),
        ..UserChanges::default()
    };
    assert_eq!(
        store
            .update_user(&bob.id, &clear)
            .await
            .unwrap()
            .monthly_budget_usd,
        None
    );
}

#[tokio::test]
async fn users_are_listed_with_monthly_usage() {
    use veilgate_store::repo::usage::UsageRecord;
    let store = Store::memory().await.unwrap();
    store.create_user("alice", PASSWORD).await.unwrap();
    let bob = store.create_user("bob", PASSWORD).await.unwrap();
    let mut record = UsageRecord::new("r1");
    record.user_id = Some(bob.id.clone());
    record.provider = Some("cloud".into());
    record.cost_usd = 0.5;
    store.record(&record).await.unwrap();
    let users = store.list_users().await.unwrap();
    assert_eq!(users[0].user.username, "bob");
    assert_eq!(users[0].month_requests, 1);
    assert_eq!(users[0].month_cloud, 1);
    let text = serde_json::to_string(&users).unwrap();
    assert!(!text.contains("password_hash"));
}

#[tokio::test]
async fn deleting_an_account_removes_its_data_and_promotes() {
    use veilgate_store::repo::usage::{Scope, UsageRecord};
    let store = Store::memory().await.unwrap();
    let alice = store.create_user("alice", PASSWORD).await.unwrap();
    let bob = store.create_user("bob", PASSWORD).await.unwrap();
    store.create_user("carol", PASSWORD).await.unwrap();
    let mut record = UsageRecord::new("mine");
    record.user_id = Some(alice.id.clone());
    store.record(&record).await.unwrap();
    store
        .sync_conversations(
            &alice.id,
            &[ConversationSave {
                id: "c1".into(),
                data: vec![1, 2, 3],
                size: 3,
            }],
            &[],
            1_000,
        )
        .await
        .unwrap();
    assert!(store.delete_user(&alice.id).await.unwrap());
    assert!(!store.delete_user(&alice.id).await.unwrap());
    assert_eq!(
        store.stats(7, 0, Scope::default()).await.unwrap()["requests"],
        0
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversations")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert!(store.get_user(&bob.id).await.unwrap().unwrap().is_admin);
    let carol = store.get_user("carol").await.unwrap().unwrap();
    assert!(!carol.is_admin);
    assert!(store.create_user("alice", PASSWORD).await.is_ok());
}

#[tokio::test]
async fn conversations_sync_changes_and_list_every_id() {
    let store = Store::memory().await.unwrap();
    let alice = store.create_user("alice", PASSWORD).await.unwrap();
    let save = |id: &str, data: &[u8]| ConversationSave {
        id: id.into(),
        data: data.to_vec(),
        size: data.len() as i64,
    };
    store
        .sync_conversations(&alice.id, &[save("c1", b"one")], &[], 1_000)
        .await
        .unwrap();
    let (items, ids) = store.list_conversations(&alice.id, None).await.unwrap();
    assert_eq!(ids, ["c1"]);
    let since = items[0].updated_at;
    let (items, _) = store
        .list_conversations(&alice.id, Some(since))
        .await
        .unwrap();
    assert!(items.is_empty());
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    store
        .sync_conversations(&alice.id, &[save("c2", b"two")], &[], 1_000)
        .await
        .unwrap();
    let (later, ids) = store
        .list_conversations(&alice.id, Some(since))
        .await
        .unwrap();
    assert_eq!(
        later.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["c2"]
    );
    assert_eq!(ids.len(), 2);
    store
        .sync_conversations(&alice.id, &[save("c1", b"edited")], &["c2".into()], 1_000)
        .await
        .unwrap();
    let (items, ids) = store.list_conversations(&alice.id, None).await.unwrap();
    assert_eq!(ids, ["c1"]);
    assert_eq!(items[0].data, b"edited");
}

#[tokio::test]
async fn conversations_are_private() {
    let store = Store::memory().await.unwrap();
    let alice = store.create_user("alice", PASSWORD).await.unwrap();
    let bob = store.create_user("bob", PASSWORD).await.unwrap();
    let item = ConversationSave {
        id: "c1".into(),
        data: b"x".to_vec(),
        size: 1,
    };
    store
        .sync_conversations(&alice.id, &[item], &[], 1_000)
        .await
        .unwrap();
    assert!(
        store
            .list_conversations(&bob.id, None)
            .await
            .unwrap()
            .1
            .is_empty()
    );
    store
        .sync_conversations(&bob.id, &[], &["c1".into()], 1_000)
        .await
        .unwrap();
    assert_eq!(
        store.list_conversations(&alice.id, None).await.unwrap().1,
        ["c1"]
    );
}

#[tokio::test]
async fn storage_limit_rolls_back_and_deleting_still_works() {
    let store = Store::memory().await.unwrap();
    let alice = store.create_user("alice", PASSWORD).await.unwrap();
    let big = ConversationSave {
        id: "c1".into(),
        data: vec![0; 2000],
        size: 2000,
    };
    let result = store.sync_conversations(&alice.id, &[big], &[], 1048).await;
    assert!(matches!(result, Err(StoreError::StorageFull(2000))));
    assert!(
        store
            .list_conversations(&alice.id, None)
            .await
            .unwrap()
            .1
            .is_empty()
    );
    assert!(
        store
            .sync_conversations(&alice.id, &[], &["c1".into()], 1048)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn share_links_keep_their_id_and_belong_to_the_owner() {
    let store = Store::memory().await.unwrap();
    let alice = store.create_user("alice", PASSWORD).await.unwrap();
    let bob = store.create_user("bob", PASSWORD).await.unwrap();
    let created = store
        .save_share(&alice.id, "c1", "accounts", b"v1")
        .await
        .unwrap();
    assert_eq!(created.visibility, "accounts");
    let again = store
        .save_share(&alice.id, "c1", "public", b"v2")
        .await
        .unwrap();
    assert_eq!(again.id, created.id);
    let found = store.get_share(&created.id).await.unwrap().unwrap();
    assert_eq!(
        (found.owner.as_str(), found.visibility.as_str()),
        ("alice", "public")
    );
    assert_eq!(found.data, b"v2");
    let mine = store.list_shares(&alice.id).await.unwrap();
    assert_eq!(
        mine.iter()
            .map(|s| s.conversation_id.as_str())
            .collect::<Vec<_>>(),
        ["c1"]
    );
    assert!(!store.delete_share(&created.id, &bob.id).await.unwrap());
    assert!(store.delete_share(&created.id, &alice.id).await.unwrap());
    assert!(store.get_share(&created.id).await.unwrap().is_none());
}

#[tokio::test]
async fn shared_chats_members_updates_and_leaving() {
    let store = Store::memory().await.unwrap();
    let alice = store.create_user("alice", PASSWORD).await.unwrap();
    let bob = store.create_user("bob", PASSWORD).await.unwrap();
    let carol = store.create_user("carol", PASSWORD).await.unwrap();
    store
        .create_shared_chat("shared-1", &alice.id, b"v1", std::slice::from_ref(&bob.id))
        .await
        .unwrap();
    assert!(store.is_shared_chat("shared-1").await.unwrap());
    let (chats, ids) = store.shared_chats_for(&bob.id, None).await.unwrap();
    assert_eq!(ids, ["shared-1"]);
    assert_eq!(chats[0].owner, "alice");
    assert_eq!(chats[0].members, ["alice", "bob"]);
    assert!(
        store
            .shared_chats_for(&carol.id, None)
            .await
            .unwrap()
            .1
            .is_empty()
    );

    let updated = store
        .update_shared_chat("shared-1", &bob.id, |data| [data, b"+b".to_vec()].concat())
        .await
        .unwrap();
    assert!(updated.is_some());
    assert!(
        store
            .update_shared_chat("shared-1", &carol.id, |d| d)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.shared_chats_for(&alice.id, None).await.unwrap().0[0].data,
        b"v1+b"
    );

    assert!(
        !store
            .change_shared_chat_members("shared-1", &bob.id, std::slice::from_ref(&carol.id), &[])
            .await
            .unwrap()
    );
    assert!(
        store
            .change_shared_chat_members(
                "shared-1",
                &alice.id,
                std::slice::from_ref(&carol.id),
                std::slice::from_ref(&alice.id)
            )
            .await
            .unwrap()
    );
    let members = &store.shared_chats_for(&carol.id, None).await.unwrap().0[0].members;
    assert_eq!(members, &["alice", "bob", "carol"]);

    assert_eq!(
        store.leave_shared_chat("shared-1", &bob.id).await.unwrap(),
        "left"
    );
    assert_eq!(
        store.leave_shared_chat("shared-1", &bob.id).await.unwrap(),
        ""
    );
    let members = &store.shared_chats_for(&alice.id, None).await.unwrap().0[0].members;
    assert_eq!(members, &["alice", "carol"]);
    assert_eq!(
        store
            .leave_shared_chat("shared-1", &alice.id)
            .await
            .unwrap(),
        "deleted"
    );
    assert!(
        store
            .shared_chats_for(&carol.id, None)
            .await
            .unwrap()
            .1
            .is_empty()
    );
    assert!(!store.is_shared_chat("shared-1").await.unwrap());
}

#[tokio::test]
async fn single_sign_on_accounts() {
    let store = Store::memory().await.unwrap();
    assert!(
        store
            .sso_user("sub-1", None, "ann", false)
            .await
            .unwrap()
            .is_none()
    );
    let first = store
        .sso_user("sub-1", Some("a@x.com"), "ann", true)
        .await
        .unwrap()
        .unwrap();
    assert!(first.is_admin && first.sso && !first.has_password);
    let again = store
        .sso_user("sub-1", None, "ann", false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.id, first.id);
    let second = store
        .sso_user("sub-2", None, "ann", true)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.username, "ann-2");
    let password_user = store.create_user("carl", PASSWORD).await.unwrap();
    assert!(matches!(
        store.link_sso(&password_user.id, "sub-1", None).await,
        Err(StoreError::IdentityTaken(name)) if name == "ann"
    ));
    let linked = store
        .link_sso(&password_user.id, "sub-3", Some("c@x.com"))
        .await
        .unwrap();
    assert!(linked.sso);
    assert!(!store.unlink_sso(&password_user.id).await.unwrap().sso);
    assert!(matches!(
        store.link_sso("usr_none", "sub-9", None).await,
        Err(StoreError::UnknownUser(_))
    ));
}

#[tokio::test]
async fn tool_items_and_settings() {
    use serde_json::json;
    let store = Store::memory().await.unwrap();
    let alice = store.create_user("alice", PASSWORD).await.unwrap();
    let shared = store
        .save_tool_item(None, None, "tool", "search", &json!({"url": "https://x"}))
        .await
        .unwrap();
    let own = store
        .save_tool_item(None, Some(&alice.id), "tool", "search", &json!({}))
        .await
        .unwrap();
    assert!(matches!(
        store
            .save_tool_item(None, Some(&alice.id), "tool", "search", &json!({}))
            .await,
        Err(StoreError::DuplicateToolItem { .. })
    ));
    let listed = store
        .list_tool_items(Some(&alice.id), Some("tool"))
        .await
        .unwrap();
    assert_eq!(
        listed.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        [own.id.as_str(), shared.id.as_str()]
    );
    assert_eq!(store.count_tool_items(None).await.unwrap(), 1);
    assert!(store.delete_tool_item(&own.id).await.unwrap());
    store
        .save_setting("gateway", &json!({"allow_registration": false}))
        .await
        .unwrap();
    store
        .save_setting("gateway", &json!({"allow_registration": true}))
        .await
        .unwrap();
    assert_eq!(
        store.load_setting("gateway").await.unwrap(),
        Some(json!({"allow_registration": true}))
    );
    assert_eq!(store.load_setting("missing").await.unwrap(), None);
    assert!(
        store
            .set_redact_off(
                Some(&alice.id),
                None,
                &["phone".into(), "email".into(), "phone".into()]
            )
            .await
            .unwrap()
    );
    assert_eq!(
        store.get_user(&alice.id).await.unwrap().unwrap().redact_off,
        ["email", "phone"]
    );
}
