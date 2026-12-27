//! Explicit duration and size units at the configuration input boundary.
use std::time::Duration;

use iroha_config_base::{
    read::ConfigReader,
    toml::TomlSource,
    util::{Bytes, DurationMs},
};
use norito::json::{self, JsonDeserialize};

#[test]
fn duration_spans_have_case_sensitive_units_and_exact_fixed_lengths() {
    for (units, expected) in [
        ("ns nsec", Duration::from_nanos(1)),
        ("us usec", Duration::from_micros(1)),
        ("ms msec", Duration::from_millis(1)),
        ("s sec second seconds", Duration::from_secs(1)),
        ("m min minute minutes", Duration::from_secs(60)),
        ("h hr hour hours", Duration::from_secs(3_600)),
        ("d day days", Duration::from_secs(86_400)),
        ("w week weeks", Duration::from_secs(604_800)),
        ("M month months", Duration::from_secs(2_630_016)),
        ("y year years", Duration::from_secs(31_557_600)),
    ] {
        for unit in units.split_whitespace() {
            assert_eq!(
                format!("1{unit}").parse::<DurationMs>().unwrap().get(),
                expected
            );
        }
    }
    for (input, expected) in [
        ("550", Duration::from_millis(550)),
        ("1hour 12min 5s", Duration::from_secs(4_325)),
        ("2years 2min 12us", Duration::new(63_115_320, 12_000)),
        ("1h30m\t5s", Duration::from_secs(5_405)),
        ("999us1000ns", Duration::from_millis(1)),
        ("18446744073709551615ms", Duration::from_millis(u64::MAX)),
    ] {
        assert_eq!(input.parse::<DurationMs>().unwrap().get(), expected);
    }
}

#[test]
fn decimal_and_binary_size_terms_sum_exactly() {
    for (input, expected) in [
        ("42B", 42),
        ("1KB", 1_000),
        ("1KiB", 1 << 10),
        ("1MiB", 1 << 20),
        ("1GB 5MB", 1_005_000_000),
        ("1GiB1MB", (1 << 30) + 1_000_000),
        ("1TB", 1_000_000_000_000),
        ("1TiB", 1 << 40),
        ("1PB", 1_000_000_000_000_000),
        ("1PiB", 1 << 50),
        ("18446744073709551614B 1B", u64::MAX),
    ] {
        assert_eq!(input.parse::<Bytes>().unwrap().get(), expected);
    }
}

#[test]
fn malformed_ambiguous_or_overflowing_quantities_are_rejected() {
    for input in ["", " ", "-1", "1.5", "1_000", "18446744073709551616", "💾"] {
        assert!(input.parse::<Bytes>().is_err(), "{input:?}");
        assert!(input.parse::<DurationMs>().is_err(), "{input:?}");
    }
    for input in [
        "1h 2",
        "1 h",
        "1.5s",
        "h",
        "1msx",
        "1ms-2ms",
        "1B",
        "1S",
        "18446744073709551615ms 1ns",
        "18446744073709551615years",
        "340282366920938463463374607431768211455ns1ns",
    ] {
        assert!(input.parse::<DurationMs>().is_err(), "{input:?}");
        assert!(DurationMs::json_from_value(&json::Value::String(input.into())).is_err());
    }
    for input in [
        "1KB 2",
        "1 K",
        "1.5MiB",
        "1kB",
        "1Kb",
        "1ms",
        "1KiB!",
        "1MB+1KB",
        "18446744073709551615B1B",
        "18446744073709551615PiB",
        "340282366920938463463374607431768211455PB",
    ] {
        assert!(input.parse::<Bytes>().is_err(), "{input:?}");
        assert!(Bytes::json_from_value(&json::Value::String(input.into())).is_err());
    }
}

#[test]
fn string_and_numeric_json_inputs_share_the_canonical_output() {
    let timeout: DurationMs = json::from_json(r#" "1m 500ms" "#).unwrap();
    let size: Bytes = json::from_json(r#" "1KiB 2B" "#).unwrap();
    assert_eq!(json::to_json(&timeout).unwrap(), "60500");
    assert_eq!(json::to_json(&size).unwrap(), "1026");
    assert_eq!(
        norito::encode_canonical(&timeout).unwrap(),
        norito::encode_canonical(&DurationMs(Duration::from_millis(60_500))).unwrap()
    );
    assert_eq!(
        norito::encode_canonical(&size).unwrap(),
        norito::encode_canonical(&Bytes(1026)).unwrap()
    );
    assert!(json::from_json::<DurationMs>(r#""2s 10""#).is_err());
    assert!(json::from_json::<Bytes>(r#""5MB 1s""#).is_err());
}

#[test]
fn toml_reader_accepts_units_only_for_typed_fields() {
    for table in [
        toml::toml! { timeout_ms = "1m30s"
        bytes = "1MiB 5KB" },
        toml::toml! { timeout_ms = 90_000
        bytes = 1_053_576 },
    ] {
        let mut reader = ConfigReader::new()
            .without_env()
            .with_toml_source(TomlSource::inline(table));
        let timeout = reader
            .read_parameter::<DurationMs>(["timeout_ms"])
            .value_required()
            .finish();
        let size = reader
            .read_parameter::<Bytes>(["bytes"])
            .value_required()
            .finish();
        reader.into_result().unwrap();
        assert_eq!(timeout.unwrap().get(), Duration::from_secs(90));
        assert_eq!(size.unwrap().get(), 1_053_576);
    }

    let mut reader = ConfigReader::new()
        .without_env()
        .with_toml_source(TomlSource::inline(toml::toml! { count = "1KB" }));
    let _ = reader
        .read_parameter::<u64>(["count"])
        .value_required()
        .finish();
    assert!(reader.into_result().is_err());
}
