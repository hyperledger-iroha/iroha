//! Summaries of what an observer of the link can measure.

use super::link::Departure;
use norito::{json, json::Value};
use std::time::{Duration, Instant};

/// Smallest packet that can carry a strict cell.
pub(super) const CELL_PACKET_BYTES: usize = 1_024;

/// Nearest-rank percentiles of an unordered sample, in microseconds.
pub(super) fn percentiles(samples: &[Duration]) -> Value {
    let mut sorted: Vec<u64> = samples
        .iter()
        .map(|sample| u64::try_from(sample.as_micros()).unwrap_or(u64::MAX))
        .collect();
    sorted.sort_unstable();
    let rank = |per_mille: usize| {
        let index = (sorted.len() * per_mille).div_ceil(1_000).max(1) - 1;
        sorted.get(index).copied().unwrap_or(0)
    };
    json!({
        "count": (sorted.len() as u64),
        "min_us": (rank(0)),
        "p01_us": (rank(10)),
        "p50_us": (rank(500)),
        "p99_us": (rank(990)),
        "p999_us": (rank(999)),
        "max_us": (rank(1_000)),
    })
}

/// Packet timing and sizes in `[from, until)`.
pub(super) struct Observation {
    /// Intervals between consecutive packets that carry a cell.
    pub(super) intervals: Vec<Duration>,
    pub(super) cells: u64,
    /// Packets too small to carry a cell. Quinn emits these to acknowledge.
    pub(super) small: u64,
    /// Sizes of the packets that carry a cell.
    pub(super) sizes: Vec<usize>,
}

impl Observation {
    pub(super) fn new(departures: &[Departure], from: Instant, until: Instant) -> Self {
        let mut last = None;
        let mut observed = Self {
            intervals: Vec::new(),
            cells: 0,
            small: 0,
            sizes: Vec::new(),
        };
        for departure in departures {
            if departure.at < from || departure.at >= until {
                continue;
            }
            if departure.bytes < CELL_PACKET_BYTES {
                observed.small += 1;
                continue;
            }
            observed.cells += 1;
            observed.sizes.push(departure.bytes);
            if let Some(last) = last.replace(departure.at) {
                observed.intervals.push(departure.at - last);
            }
        }
        observed
    }

    pub(super) fn report(&self, tick: Duration) -> Value {
        let late = self.intervals.iter().filter(|gap| **gap >= tick * 3 / 2);
        let bunched = self.intervals.iter().filter(|gap| **gap < tick / 2);
        json!({
            "cells": (self.cells),
            "acknowledgement_packets": (self.small),
            "smallest_cell_packet_bytes": (self.sizes.iter().min().map_or(0, |size| *size as u64)),
            "largest_cell_packet_bytes": (self.sizes.iter().max().map_or(0, |size| *size as u64)),
            "late_intervals": (late.count() as u64),
            "bunched_intervals": (bunched.count() as u64),
            "interval": (percentiles(&self.intervals)),
        })
    }
}

/// Largest vertical distance between two empirical distributions.
///
/// With idle and saturated runs as inputs this measures how much one sample
/// reveals about whether a circuit carries payload. Zero reveals nothing.
pub(super) fn distribution_distance<T: Ord + Copy>(left: &[T], right: &[T]) -> f64 {
    if left.is_empty() || right.is_empty() {
        return 1.0;
    }
    let sorted = |samples: &[T]| {
        let mut samples = samples.to_vec();
        samples.sort_unstable();
        samples
    };
    let (left, right) = (sorted(left), sorted(right));
    let (mut i, mut j, mut distance) = (0, 0, 0.0_f64);
    while i < left.len() && j < right.len() {
        let at = left[i].min(right[j]);
        i += left[i..].iter().take_while(|sample| **sample <= at).count();
        j += right[j..]
            .iter()
            .take_while(|sample| **sample <= at)
            .count();
        let gap = i as f64 / left.len() as f64 - j as f64 / right.len() as f64;
        distance = distance.max(gap.abs());
    }
    distance
}

/// Resident memory of this process in KiB, for comparisons within one run.
///
/// # Panics
/// Panics when the OS cannot report the current resident size. Missing samples
/// must not be interpreted as zero growth.
pub(super) fn resident_kib() -> u64 {
    #[cfg(not(windows))]
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("`ps` measures the memory of this process");
    #[cfg(windows)]
    let output = {
        use std::os::windows::process::CommandExt as _;

        // WorkingSet64 is the current resident set in bytes, not its high-water mark.
        let shell = std::path::PathBuf::from(std::env::var_os("SystemRoot").expect("Windows root"))
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        std::process::Command::new(shell)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!(
                "(Get-Process -Id {}).WorkingSet64 / 1KB",
                std::process::id()
            ))
            .output()
            .expect("query the relay working set")
    };
    assert!(
        output.status.success(),
        "resident memory query failed: {output:?}"
    );
    let text = String::from_utf8_lossy(&output.stdout);
    let resident = text.trim().parse().ok().filter(|resident| *resident > 0);
    resident.unwrap_or_else(|| panic!("no resident memory reported: {output:?}"))
}

#[test]
fn the_memory_of_a_running_process_is_never_zero() {
    assert!(resident_kib() > 0);
}

#[test]
fn observation_separates_cells_from_acknowledgements_and_the_setup_phase() {
    let start = Instant::now();
    let packet = |millis, bytes| Departure {
        at: start + Duration::from_millis(millis),
        bytes,
    };
    let observed = Observation::new(
        &[
            packet(0, 1_200),
            packet(10, 1_060),
            packet(12, 40),
            packet(15, 1_064),
            packet(23, 1_060),
            packet(24, 1_060),
            packet(30, 1_060),
        ],
        start + Duration::from_millis(5),
        start + Duration::from_millis(30),
    );
    let millis: Vec<_> = observed.intervals.iter().map(Duration::as_millis).collect();
    assert_eq!(millis, [5, 8, 1]);
    assert_eq!((observed.cells, observed.small), (4, 1));
    assert_eq!(observed.sizes, [1_060, 1_064, 1_060, 1_060]);
    let report = observed.report(Duration::from_millis(5));
    assert_eq!(report["late_intervals"].as_u64(), Some(1));
    assert_eq!(report["bunched_intervals"].as_u64(), Some(1));
}

#[test]
fn distribution_distance_spans_identical_and_disjoint_samples() {
    let samples =
        |range: std::ops::Range<u64>| -> Vec<_> { range.map(Duration::from_micros).collect() };
    assert_eq!(
        distribution_distance(&samples(0..100), &samples(0..100)),
        0.0
    );
    assert_eq!(
        distribution_distance(&samples(0..100), &samples(200..300)),
        1.0
    );
    let half = distribution_distance(&samples(0..100), &samples(50..150));
    assert!((half - 0.5).abs() < 1e-9, "{half}");
    assert_eq!(distribution_distance(&[], &samples(0..1)), 1.0);
    assert_eq!(distribution_distance(&[1_060; 9], &[1_060; 4]), 0.0);
}

#[test]
fn percentiles_use_the_nearest_rank() {
    let samples: Vec<_> = (1..=1_000).rev().map(Duration::from_micros).collect();
    let report = percentiles(&samples);
    for (name, expected) in [
        ("min_us", 1),
        ("p01_us", 10),
        ("p50_us", 500),
        ("p99_us", 990),
        ("p999_us", 999),
        ("max_us", 1_000),
    ] {
        assert_eq!(report[name].as_u64(), Some(expected), "{name}");
    }
    assert_eq!(percentiles(&[])["max_us"].as_u64(), Some(0));
}
