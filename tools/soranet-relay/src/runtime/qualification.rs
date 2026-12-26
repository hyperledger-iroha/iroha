//! Wall-clock transport and admission qualification on loopback.
//!
//! These measurements depend on the host, so they are ignored by default and
//! never decide an ordinary test run. `scripts/soranet_transport_qualification.py`
//! runs them in a release build and applies the acceptance criteria from
//! `specs/soranet/transport_qualification.md`. This module exists only in test
//! builds. It opens no production listener and changes no shipping gate.

use norito::json::Value;
use std::{io::Write as _, time::Duration};

mod link;
mod networks;
mod observe;
mod relay;
mod strict;

use link::LinkProfile;
use strict::{Load, Scenario};

fn setting(name: &str) -> Option<String> {
    std::env::var(format!("SORANET_QUALIFY_{name}")).ok()
}

fn run_seconds() -> Duration {
    Duration::from_secs(setting("SECONDS").map_or(10, |value| value.parse().unwrap()))
}

fn seed() -> u64 {
    setting("SEED").map_or(1, |value| value.parse().unwrap())
}

/// Append one report line, so that an interrupted matrix keeps its results.
fn publish(report: &Value) {
    let line = norito::json::to_json(report).unwrap();
    println!("SORANET-QUALIFICATION {line}");
    if let Some(path) = setting("OUTPUT") {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(file, "{line}").unwrap();
    }
}

fn scenarios() -> Vec<Scenario> {
    let clear = LinkProfile::CLEAR;
    let wan = LinkProfile {
        jitter: Duration::from_millis(2),
        ..LinkProfile::delayed(25)
    };
    let both = |name, profile| Scenario {
        name,
        to_relay: profile,
        to_client: profile,
        load: Load::Saturated,
        pressure: 0,
    };
    vec![
        Scenario {
            load: Load::Idle,
            ..both("clear-idle", clear)
        },
        both("clear", clear),
        Scenario {
            load: Load::Idle,
            ..both("wan-idle", wan)
        },
        both("wan", wan),
        both("loss-1", LinkProfile { loss: 0.01, ..wan }),
        both("loss-5", LinkProfile { loss: 0.05, ..wan }),
        both(
            "burst-loss",
            LinkProfile {
                burst: Some((0.002, 0.25)),
                ..wan
            },
        ),
        // The receipts for one direction travel in the cells of the other one. A receiver ends
        // the circuit when a window of 2,048 cells loses more than 20 %, and random loss of
        // 15 % stays below that in every window of a full run.
        Scenario {
            to_relay: LinkProfile { loss: 0.15, ..wan },
            ..both("acknowledgement-loss", wan)
        },
        both(
            "reorder-duplicate",
            LinkProfile {
                reorder: 0.1,
                reorder_by: Duration::from_millis(12),
                duplicate: 0.02,
                ..wan
            },
        ),
        both(
            "jitter-30ms",
            LinkProfile {
                jitter: Duration::from_millis(30),
                ..wan
            },
        ),
        both("rtt-300ms", LinkProfile::delayed(150)),
        both("mtu-1280", LinkProfile { mtu: 1_232, ..wan }),
        both(
            "narrow-link",
            LinkProfile {
                bottleneck: Some((2_500_000, 32 * 1_024)),
                ..wan
            },
        ),
        both(
            "overloaded-link",
            LinkProfile {
                bottleneck: Some((1_200_000, 32 * 1_024)),
                ..wan
            },
        ),
        Scenario {
            pressure: 1,
            ..both("cpu-pressure", clear)
        },
    ]
}

/// Circuits that a `core` relay serves at once.
const CORE_NEIGHBORS: u64 = 8;

/// Run the strict matrix, or the one scenario named by `SORANET_QUALIFY_SCENARIO`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "wall-clock qualification; run scripts/soranet_transport_qualification.py"]
async fn strict_transport_matrix() {
    let only = setting("SCENARIO");
    let selected = |name: &str| only.as_deref().is_none_or(|only| only == name);
    let (duration, seed) = (run_seconds(), seed());
    let mut reports = 0;
    let mut report = |value: Value| {
        publish(&value);
        reports += 1;
    };
    if selected("host-timer") {
        report(strict::host_timer(duration).await);
    }
    if selected("payload-visibility") {
        report(strict::payload_visibility(duration, seed).await);
    }
    for scenario in scenarios() {
        if selected(scenario.name) {
            report(strict::run(scenario, duration, seed).await.report);
        }
    }
    if selected("concurrent") {
        report(strict::concurrent(CORE_NEIGHBORS, duration, seed).await);
    }
    if selected("churn") {
        report(strict::churn(duration, seed).await);
    }
    assert_ne!(reports, 0, "unknown qualification scenario");
}

/// Run the full relay, or the one scenario named by `SORANET_QUALIFY_SCENARIO`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "wall-clock qualification; run scripts/soranet_transport_qualification.py"]
async fn relay_matrix() {
    let only = setting("SCENARIO");
    let selected = |name: &str| only.as_deref().is_none_or(|only| only == name);
    let mut reports = 0;
    let mut report = |value: Value| {
        publish(&value);
        reports += 1;
    };
    if selected("relay-flood") {
        report(relay::flood(run_seconds()).await);
    }
    if selected("relay-crowd") {
        report(relay::crowd().await);
    }
    if selected("relay-churn") {
        report(relay::churn(run_seconds()).await);
    }
    if selected("relay-shutdown") {
        report(relay::shutdown().await);
    }
    assert_ne!(reports, 0, "unknown qualification scenario");
}
