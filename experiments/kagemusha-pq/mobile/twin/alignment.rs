//! Fixed permutation shared by the diagnostic prover, separate reader and circuit tests.
use super::*;
pub(super) const COPIES: usize = 7471;

/// Slots 0 and 1 are reserved. Slots 2..=111 cover internal wires.
/// Only use 112..=123 when also accounting for Last output exceptions.
pub(super) fn slot(phase: usize, wire: usize, include_last: bool) -> Option<usize> {
    match (phase, wire) {
        (0, 12..=23) => Some(wire - 12 + 2),
        (0, 25..=52) => Some(wire - 25 + 14),
        (1, 0..=11) => Some(wire + 2),
        (1, 12..=52) => Some(wire - 12 + 42),
        (2, 0..=11) => Some(wire + 42),
        (2, 12..=23) if include_last => Some(wire - 12 + 112),
        (2, 24..=52) => Some(wire - 24 + 83),
        _ => None,
    }
}

/// This is an ENCODED table address, before applying the inverse scatter.
pub(super) fn address(k: usize, s: usize) -> usize {
    assert!(k < COPIES && (2..=123).contains(&s));
    128 * (k + 2) + s
}

use self::COPIES as TRIPLES;
pub(super) fn bases(kinds: &[GateRef<F, 2>], rows: &[Row]) -> Result<[usize; 3]> {
    let mut out = [0; 3];
    for (phase, label) in ["First", "Middle", "Last"].into_iter().enumerate() {
        let name = format!("WalletPoseidon2Thirds53({label})");
        let k = kinds
            .iter()
            .position(|g| g.0.id() == name)
            .ok_or_else(|| anyhow::anyhow!("missing phase"))?;
        let base = rows
            .iter()
            .position(|r| r.k == k)
            .ok_or_else(|| anyhow::anyhow!("empty phase"))?;
        ensure!(
            rows.iter().filter(|r| r.k == k).count() == TRIPLES
                && rows[base..base + TRIPLES].iter().all(|r| r.k == k)
        );
        out[phase] = base;
    }
    Ok(out)
}
// Reorder only private copy classes. Reserve a per-permutation block for
// the repeated template. Any alias or fixed/public deviation is accounted
// for in the residual graph. Leave every original row in place.
pub(super) fn align(
    kinds: &[GateRef<F, 2>],
    rows: &mut [Row],
    private: &mut [Target],
) -> Result<()> {
    let base = bases(kinds, rows)?;
    let layout = point::source_map()?;
    let mut dst = vec![usize::MAX; private.len()];
    let mut used = vec![false; private.len()];
    for (phase, start) in base.into_iter().enumerate() {
        for k in 0..TRIPLES {
            for (j, &id) in rows[start + k].src.iter().enumerate() {
                let Some(s) = slot(phase, j, true) else {
                    continue;
                };
                let pos = layout[address(k, s)];
                ensure!(pos < private.len(), "reserved address overlap");
                if id < PUB && dst[id as usize] == usize::MAX && !used[pos] {
                    dst[id as usize] = pos;
                    used[pos] = true;
                }
            }
        }
    }
    let mut free = (0..private.len()).filter(|&j| !used[j]);
    for a in &mut dst {
        if *a == usize::MAX {
            *a = free.next().ok_or_else(|| anyhow::anyhow!("missing slot"))?;
        }
    }
    ensure!(free.next().is_none());
    let original = private.to_vec();
    used.fill(false);
    for (i, &a) in dst.iter().enumerate() {
        ensure!(!used[a]);
        used[a] = true;
        private[a] = original[i];
    }
    for row in rows {
        for id in &mut row.src {
            if *id < PUB {
                let old = *id as usize;
                *id = dst[old] as u32;
                ensure!(
                    private[*id as usize] == original[old],
                    "copy-class permutation"
                );
            }
        }
    }
    Ok(())
}
