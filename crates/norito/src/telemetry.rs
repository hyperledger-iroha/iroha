//! Process-wide codec counters and their JSON export.
//!
//! Updates are relaxed and a snapshot reads one counter at a time, so work on
//! another thread can land between two fields of the same snapshot.
use std::sync::atomic::{AtomicU64, Ordering};

use crate::json::{Map, Value};

/// Declare the counters of one module. Each entry is a counter's only
/// declaration: storage, snapshot field, reset and JSON key come from it.
macro_rules! counters {
    ($($(#[doc = $doc:literal])+ $(#[cfg($cfg:meta)])? $name:ident,)+) => {
        /// The counters at the time of the call.
        #[derive(Clone, Copy, Debug)]
        pub struct Snapshot {
            $($(#[doc = $doc])+ $(#[cfg($cfg)])? pub $name: u64,)+
        }

        struct Counters {
            $($(#[cfg($cfg)])? $name: AtomicU64,)+
        }

        static COUNTERS: Counters = Counters {
            $($(#[cfg($cfg)])? $name: AtomicU64::new(0),)+
        };

        /// Read every counter.
        pub fn snapshot() -> Snapshot {
            Snapshot {
                $($(#[cfg($cfg)])? $name: COUNTERS.$name.load(Ordering::Relaxed),)+
            }
        }

        /// Set every counter to zero (intended for examples, benches and tests).
        pub fn reset() {
            $($(#[cfg($cfg)])? COUNTERS.$name.store(0, Ordering::Relaxed);)+
        }

        /// Export the counters as a JSON object keyed by counter name.
        pub fn json_value() -> Value {
            let counters = snapshot();
            let mut object = Map::new();
            $($(#[cfg($cfg)])? object.insert(stringify!($name).into(), counters.$name.into());)+
            Value::Object(object)
        }

        /// Subtract two exports. Keys that are not numbers in both are left out.
        pub fn delta_json(prev: &Value, curr: &Value) -> Value {
            let names = [$($(#[cfg($cfg)])? stringify!($name),)+];
            super::delta(&names, prev, curr)
        }
    };
}

fn add(counter: &AtomicU64, amount: u64) {
    counter.fetch_add(amount, Ordering::Relaxed);
}

fn delta(names: &[&str], prev: &Value, curr: &Value) -> Value {
    let mut object = Map::new();
    for &name in names {
        if let (Some(Value::Number(prev)), Some(Value::Number(curr))) =
            (prev.get(name), curr.get(name))
        {
            let [prev, curr] = [prev, curr].map(|number| number.as_u64().unwrap_or(0));
            object.insert(name.into(), curr.saturating_sub(prev).into());
        }
    }
    Value::Object(object)
}

/// Layout choices of the adaptive row encoders and their rank caches.
pub mod columnar {
    use super::*;
    use crate::columnar::{ADAPTIVE_TAG_AOS, ADAPTIVE_TAG_NCB};

    counters! {
        /// Payloads written as rows (AoS).
        aos_selected,
        /// Payloads written as columns (NCB).
        ncb_selected,
        /// Payloads whose two layouts were both measured.
        probes,
        /// Size difference between the measured layouts.
        bytes_saved_total,
        /// Rank caches built for an optional column.
        cache_builds,
        /// Rows covered by those caches.
        cache_rows_total,
        /// Columns refused because a cache would exceed its row limit.
        cache_rejects,
        /// Rows in the refused columns.
        cache_reject_rows_total,
        /// Time spent on the row layout of measured payloads.
        #[cfg(feature = "adaptive-telemetry")]
        aos_time_ns_total,
        /// Time spent on the column layout of measured payloads.
        #[cfg(feature = "adaptive-telemetry")]
        ncb_time_ns_total,
    }

    pub(crate) fn record_selection(tag: u8) {
        match tag {
            ADAPTIVE_TAG_AOS => add(&COUNTERS.aos_selected, 1),
            ADAPTIVE_TAG_NCB => add(&COUNTERS.ncb_selected, 1),
            _ => {}
        }
    }

    pub(crate) fn record_probe(tag: u8, aos_len: usize, ncb_len: usize) {
        add(&COUNTERS.probes, 1);
        record_selection(tag);
        add(
            &COUNTERS.bytes_saved_total,
            aos_len.abs_diff(ncb_len) as u64,
        );
    }

    #[cfg(feature = "adaptive-telemetry")]
    pub(crate) fn record_probe_times(aos_ns: u64, ncb_ns: u64) {
        add(&COUNTERS.aos_time_ns_total, aos_ns);
        add(&COUNTERS.ncb_time_ns_total, ncb_ns);
    }

    pub(crate) fn record_cache_build(rows: usize) {
        add(&COUNTERS.cache_builds, 1);
        add(&COUNTERS.cache_rows_total, rows as u64);
    }

    pub(crate) fn record_cache_reject(rows: usize) {
        add(&COUNTERS.cache_rejects, 1);
        add(&COUNTERS.cache_reject_rows_total, rows as u64);
    }
}

/// Compression choices of the framed encoders.
pub mod compression {
    use super::*;

    counters! {
        /// Frames encoded.
        calls,
        /// Frames whose body stayed uncompressed.
        none_selected,
        /// Frames whose body was compressed with zstd.
        zstd_selected,
        /// Payload bytes before compression.
        bytes_in_total,
        /// Body bytes after compression, without header or padding.
        bytes_out_total,
        /// Time spent choosing and running the compressor.
        #[cfg(feature = "adaptive-telemetry")]
        compress_time_ns_total,
    }

    pub(crate) fn record(zstd: bool, bytes_in: usize, bytes_out: usize, _elapsed_ns: u64) {
        add(&COUNTERS.calls, 1);
        let selected = if zstd {
            &COUNTERS.zstd_selected
        } else {
            &COUNTERS.none_selected
        };
        add(selected, 1);
        add(&COUNTERS.bytes_in_total, bytes_in as u64);
        add(&COUNTERS.bytes_out_total, bytes_out as u64);
        #[cfg(feature = "adaptive-telemetry")]
        add(&COUNTERS.compress_time_ns_total, _elapsed_ns);
    }
}

/// Reset the columnar and compression counters (intended for examples, benches and tests).
pub fn reset_all() {
    columnar::reset();
    compression::reset();
}

/// Export both counter sets as one JSON object.
pub fn snapshot_json_value() -> Value {
    Value::Object(Map::from([
        ("columnar".into(), columnar::json_value()),
        ("compression".into(), compression::json_value()),
    ]))
}

/// Export both counter sets as compact JSON text.
pub fn snapshot_json_string() -> String {
    crate::json::to_string(&snapshot_json_value()).unwrap_or_else(|_| "{}".into())
}

/// Subtract two aggregate exports field by field.
pub fn snapshot_delta_json(prev: &Value, curr: &Value) -> Value {
    let pair = |set| [prev, curr].map(|export| export.get(set).unwrap_or(&Value::Null));
    let [old_columnar, new_columnar] = pair("columnar");
    let [old_compression, new_compression] = pair("compression");
    Value::Object(Map::from([
        (
            "columnar".into(),
            columnar::delta_json(old_columnar, new_columnar),
        ),
        (
            "compression".into(),
            compression::delta_json(old_compression, new_compression),
        ),
    ]))
}

/// Measures codec work. Without `adaptive-telemetry` it reads no clock and reports zero.
pub(crate) struct Timer(#[cfg(feature = "adaptive-telemetry")] std::time::Instant);

impl Timer {
    #[inline]
    pub(crate) fn start() -> Self {
        Self(
            #[cfg(feature = "adaptive-telemetry")]
            std::time::Instant::now(),
        )
    }

    #[inline]
    pub(crate) fn elapsed_ns(self) -> u64 {
        #[cfg(feature = "adaptive-telemetry")]
        return u64::try_from(self.0.elapsed().as_nanos()).unwrap_or(u64::MAX);
        #[cfg(not(feature = "adaptive-telemetry"))]
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
        Value::Object(entries.map(|(key, value)| (key.into(), value)).into())
    }

    #[test]
    fn delta_saturates_and_skips_keys_that_are_not_numbers_in_both() {
        let prev = object([
            ("grew", 2u64.into()),
            ("reset", 9u64.into()),
            ("only_prev", 1u64.into()),
            ("text", "1".into()),
        ]);
        let curr = object([
            ("grew", 7u64.into()),
            ("reset", 4u64.into()),
            ("only_curr", 1u64.into()),
            ("text", 3u64.into()),
            ("undeclared", 5u64.into()),
        ]);
        let names = ["grew", "reset", "only_prev", "only_curr", "text"];
        assert_eq!(
            delta(&names, &prev, &curr),
            object([("grew", 5u64.into()), ("reset", 0u64.into())])
        );
        assert_eq!(delta(&names, &Value::Null, &curr), object([]));
    }

    #[test]
    fn every_counter_is_exported_and_has_a_delta() {
        let export = snapshot_json_value();
        let delta = snapshot_delta_json(&export, &export);
        let timed = usize::from(cfg!(feature = "adaptive-telemetry"));
        for (set, counters) in [("columnar", 8 + 2 * timed), ("compression", 5 + timed)] {
            let exported = export.get(set).and_then(Value::as_object).unwrap();
            assert_eq!(exported.len(), counters);
            let differences = delta.get(set).and_then(Value::as_object).unwrap();
            assert!(differences.keys().eq(exported.keys()));
            assert!(differences.values().all(|value| value.as_u64() == Some(0)));
        }
        let missing = snapshot_delta_json(&Value::Null, &export);
        assert_eq!(missing.get("columnar"), Some(&object([])));
        assert_eq!(missing.get("compression"), Some(&object([])));
    }

    #[test]
    fn timer_reports_time_only_with_adaptive_telemetry() {
        let timer = Timer::start();
        std::thread::sleep(std::time::Duration::from_millis(1));
        assert_eq!(timer.elapsed_ns() > 0, cfg!(feature = "adaptive-telemetry"));
    }
}
