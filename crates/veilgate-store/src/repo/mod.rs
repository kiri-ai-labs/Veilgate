pub mod api_keys;
pub mod auto_route_choices;
pub mod cloud_charges;
pub mod conversations;
pub mod model_config;
pub mod settings;
pub mod sharing;
pub mod tools;
pub mod usage;
pub mod users;

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use sqlx::sqlite::SqliteRow;
use sqlx::{Column, Row, TypeInfo, ValueRef};

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn key_hash(secret: &str) -> String {
    format!("{:x}", Sha256::digest(secret.as_bytes()))
}

pub fn month_start_at(now: f64) -> f64 {
    let days = (now / 86_400.0).floor() as i64;
    let doe = (days + 719_468).rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    ((days - (day - 1)) * 86_400) as f64
}

pub fn month_start() -> f64 {
    month_start_at(now())
}

pub(crate) fn row_to_map(row: &SqliteRow) -> Map<String, Value> {
    let mut map = Map::new();
    for (index, column) in row.columns().iter().enumerate() {
        let value = match row.try_get_raw(index) {
            Ok(raw) if !raw.is_null() => match raw.type_info().name() {
                "INTEGER" | "INT" | "BIGINT" | "BOOLEAN" | "INT8" => row
                    .try_get_unchecked::<i64, _>(index)
                    .map(Value::from)
                    .unwrap_or(Value::Null),
                "REAL" | "FLOAT" | "DOUBLE" => row
                    .try_get_unchecked::<f64, _>(index)
                    .map(Value::from)
                    .unwrap_or(Value::Null),
                "BLOB" => Value::Null,
                _ => row
                    .try_get_unchecked::<String, _>(index)
                    .map(Value::from)
                    .unwrap_or(Value::Null),
            },
            _ => Value::Null,
        };
        map.insert(column.name().to_string(), value);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_start_is_the_first_of_the_month_utc() {
        assert_eq!(month_start_at(1_704_151_800.0), 1_704_067_200.0);
        assert_eq!(month_start_at(1_709_208_000.0), 1_706_745_600.0);
        assert_eq!(month_start_at(1_704_067_199.0), 1_701_388_800.0);
        assert_eq!(month_start_at(1_704_067_200.0), 1_704_067_200.0);
    }
}
