use std::process::Command;

use veilgate_store::Store;

const PASSWORD: &str = "correct horse";

fn veilgate(db: &std::path::Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_veilgate"))
        .args(args)
        .env("USAGE_DB_PATH", db)
        .current_dir(db.parent().unwrap())
        .output()
        .unwrap();
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr),
    )
}

#[tokio::test]
async fn command_line_resets_a_forgotten_password() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cli.db");
    {
        let store = Store::open(path.to_str().unwrap()).await.unwrap();
        store.create_user("alice", PASSWORD).await.unwrap();
    }

    let (ok, out) = veilgate(
        &path,
        &["reset-password", "alice", "--password", "brand new pass"],
    );
    assert!(ok, "{out}");
    assert!(out.contains("New password for alice"));
    let store = Store::open(path.to_str().unwrap()).await.unwrap();
    assert!(
        store
            .verify_login("alice", "brand new pass")
            .await
            .unwrap()
            .is_some()
    );
    let (ok, out) = veilgate(&path, &["list-users"]);
    assert!(ok && out.contains("alice"), "{out}");
}

#[tokio::test]
async fn make_admin_and_unknown_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cli.db");
    {
        let store = Store::open(path.to_str().unwrap()).await.unwrap();
        store.create_user("alice", PASSWORD).await.unwrap();
        store.create_user("bob", PASSWORD).await.unwrap();
    }
    let (ok, out) = veilgate(&path, &["make-admin", "bob"]);
    assert!(ok && out.contains("bob is now an administrator."), "{out}");
    let (ok, out) = veilgate(&path, &["make-admin", "nobody"]);
    assert!(!ok && out.contains("No account named \"nobody\"."), "{out}");
    let (ok, out) = veilgate(&path, &["reset-password", "alice", "--password", "short"]);
    assert!(!ok && out.contains("at least 8 characters"), "{out}");
}
