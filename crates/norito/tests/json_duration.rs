//! JSON duration conversion and range checks.

use norito::json;
use std::time::Duration;
#[test]
fn duration_roundtrip() {
    let d = Duration::new(3, 42);
    let json = json::to_json(&d).expect("serialize duration");
    assert_eq!(json, "{\"secs\":3,\"nanos\":42}");
    let decoded: Duration = json::from_json(&json).expect("deserialize duration");
    assert_eq!(decoded, d);
}
#[test]
fn duration_missing_fields() {
    let err = json::from_json::<Duration>("{\"secs\":3}").unwrap_err();
    assert!(err.to_string().contains("missing field"));
}

#[test]
fn duration_normalizes_nanoseconds_and_rejects_overflow() {
    let decode = |secs: u64, nanos: u32| {
        json::from_json::<Duration>(&format!(r#"{{"secs":{secs},"nanos":{nanos}}}"#))
    };
    assert_eq!(decode(u64::MAX, 999_999_999).unwrap(), Duration::MAX);
    assert_eq!(
        decode(u64::MAX - 1, 1_000_000_000).unwrap(),
        Duration::from_secs(u64::MAX)
    );
    assert!(matches!(
        decode(u64::MAX, 1_000_000_000),
        Err(json::Error::Message(message)) if message == "duration overflow"
    ));
}
