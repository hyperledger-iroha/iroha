"""Exercise the Norito atomic budget transition used by the FASTPQ runtime proof."""

import importlib
from pathlib import Path
import shutil
import subprocess

import pytest


ROOT = Path(__file__).resolve().parents[2]
HARNESS = r"""
#[test]
fn checked_arithmetic_and_reported_totals() {
    let values = [
        0, 1, 2, 7, 8, 9, (1 << 63) - 1, 1 << 63, u64::MAX - 1, u64::MAX,
    ];
    let mut cases = 0;
    for used in values {
        for amount in values {
            for limit in values {
                let counter = AtomicU64::new(used);
                // Compute the untruncated sum independently of checked_add.
                let sum = u128::from(used) + u128::from(amount);
                let fits = sum <= u128::from(limit);
                let reported = sum.min(u128::from(u64::MAX)) as u64;
                let expected = if fits { Ok(reported) } else { Err(reported) };
                assert_eq!(
                    charge_atomic_budget(&counter, amount, limit),
                    expected,
                    "used={used} amount={amount} limit={limit}"
                );
                assert_eq!(
                    counter.load(Ordering::Relaxed),
                    if fits { reported } else { used },
                    "used={used} amount={amount} limit={limit}"
                );
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 1000);
    println!("Matched {cases} boundary cases for charging and refusal payloads.");
}

#[test]
fn concurrent_unit_charges() {
    const WORKERS: usize = 8;
    const REQUESTS: usize = 2048;
    const LIMIT: u64 = 4713;
    let barrier = Barrier::new(WORKERS);
    let counter = AtomicU64::new(0);
    let mut accepted = Vec::new();
    let mut refused = Vec::new();
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..WORKERS)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    (0..REQUESTS)
                        .map(|_| charge_atomic_budget(&counter, 1, LIMIT))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for thread in threads {
            for reply in thread.join().unwrap() {
                match reply {
                    Ok(total) => accepted.push(total),
                    Err(attempted) => refused.push(attempted),
                }
            }
        }
    });
    // No assumption about which worker wins an exchange.
    accepted.sort_unstable();
    assert_eq!(accepted, (1..=LIMIT).collect::<Vec<_>>());
    assert_eq!(refused.len(), WORKERS * REQUESTS - LIMIT as usize);
    assert!(refused.iter().all(|&attempted| attempted == LIMIT + 1));
    assert_eq!(counter.load(Ordering::Relaxed), LIMIT);
    println!(
        "{WORKERS} workers, {} distinct accepted totals, {} refusals at {}, final counter {LIMIT}.",
        accepted.len(), refused.len(), LIMIT + 1
    );
}
"""


def test_charge_atomic_budget(tmp_path, monkeypatch):
    """Compile the checkout's exact function and check arithmetic and contention."""
    if not shutil.which("rustc"):
        pytest.skip("requires the repository Rust toolchain")
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    catalog = importlib.import_module("isi_catalog")
    _, _, function = catalog.rust_item("crates/norito/src/core.rs::fn charge_atomic_budget(")
    source = tmp_path / "counter.rs"
    binary = tmp_path / "counter"
    source.write_text(
        "//! Test the production Norito counter transition.\n"
        "use std::sync::{Barrier, atomic::{AtomicU64, Ordering}};\n"
        + function + "\n" + HARNESS,
        encoding="utf-8",
    )
    subprocess.run(
        ["rustc", "--edition=2024", "--test", source, "-o", binary],
        cwd=ROOT, check=True, timeout=1200,
    )
    subprocess.run(
        [binary, "--test-threads=1", "--nocapture"], cwd=tmp_path, check=True, timeout=120,
    )
