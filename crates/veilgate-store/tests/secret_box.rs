use veilgate_store::SecretBox;
use veilgate_store::repo::model_config::{StoredModels, sealed, unsealed};
use veilgate_store::secret_box::PREFIX;

fn db_path(dir: &tempfile::TempDir) -> String {
    dir.path()
        .join("veilgate.db")
        .to_string_lossy()
        .into_owned()
}

#[test]
fn values_round_trip_and_plain_values_pass_through() {
    let dir = tempfile::tempdir().unwrap();
    let sealer = SecretBox::for_database(&db_path(&dir), "").unwrap();
    let value = sealer.seal("sk-secret");
    assert!(value.starts_with(PREFIX) && !value.contains("sk-secret"));
    assert_eq!(sealer.open(&value), "sk-secret");
    assert_eq!(sealer.open("legacy-plain"), "legacy-plain");
    assert_eq!(sealer.seal(""), "");
}

#[cfg(unix)]
#[test]
fn key_file_is_private_and_reused() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let first = SecretBox::for_database(&db_path(&dir), "").unwrap();
    let mode = std::fs::metadata(dir.path().join("secret.key"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(format!("{:o}", mode & 0o777), "600");
    let second = SecretBox::for_database(&db_path(&dir), "").unwrap();
    assert_eq!(second.open(&first.seal("value")), "value");
}

#[test]
fn secret_key_setting_wins_and_a_wrong_key_reads_empty() {
    let dir = tempfile::tempdir().unwrap();
    let configured = SecretBox::for_database(&db_path(&dir), "my secret").unwrap();
    assert!(!dir.path().join("secret.key").exists());
    let other = SecretBox::for_database(&db_path(&dir), "another secret").unwrap();
    assert_eq!(other.open(&configured.seal("value")), "");
}

#[test]
fn model_configuration_keys_are_sealed() {
    let dir = tempfile::tempdir().unwrap();
    let sealer = SecretBox::for_database(&db_path(&dir), "").unwrap();
    let stored = StoredModels::from_value(serde_json::json!({
        "cloud": {"api_key": "sk-cloud"},
        "local": {"api_key": "local-secret-1"},
    }))
    .unwrap();
    let data = sealed(&stored, &sealer);
    assert!(!data.to_string().contains("sk-cloud"));
    assert!(
        !data["local"]["api_key"]
            .as_str()
            .unwrap()
            .contains("local-secret-1")
    );
    assert_eq!(
        unsealed(data, &sealer).unwrap().cloud.base.api_key,
        "sk-cloud"
    );
}
