#!/usr/bin/env python3
"""Compare the Rust membership cut and block-height reads with Lean.

Build Fastpq first. The harness substitutes small ordered keys and an
already gated input projection for the block reader. The two functions
that select heights and align carriers are copied from their Rust owners.
"""

from itertools import product
from pathlib import Path
import subprocess
import tempfile

from isi_catalog import LEAN, ROOT, rust_item

CUT = "crates/iroha_core/src/state/storage_transactions.rs::fn membership_at_cut<Q>("
HEIGHTS = "crates/iroha_core/src/block.rs::fn committed_transaction_heights<'b>("
CLI = "tools/FastpqBlockReplay.lean"
MAX = 2**64 - 1
COUNT = 4 * 2 * 8 * 4**3

TYPES = r"""
//! Replay of the production storage cut and signed/carrier alignment.
use std::{
    borrow::Borrow,
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    num::NonZeroUsize,
};

type Key = usize;
type Value = NonZeroUsize;
type HistoryReader<'a> = BTreeMap<Key, Value>;
struct BlockInfo { height: Value, transactions: BTreeSet<Key> }
struct View<'a> { latest: Option<&'a BlockInfo>, history: &'a HistoryReader<'a>, undo: bool }
trait TransactionsReadOnly { fn get(&self, key: &Key) -> Option<Value>; }
impl TransactionsReadOnly for View<'_> {
    fn get(&self, key: &Key) -> Option<Value> {
        membership_at_cut(self.latest, self.history, self.undo, key)
    }
}

struct Reveal { outer: Key, inner: Key }
impl Reveal {
    fn signed_transaction(&self) -> &Key { &self.inner }
}
enum TransactionEntrypoint {
    External(Key), SealedReveal(Reveal), SealedCommitment(Key), AnonymousBallot(Key),
}
impl TransactionEntrypoint {
    fn hash(&self) -> Key {
        match self {
            Self::External(k) | Self::SealedCommitment(k) | Self::AnonymousBallot(k) => *k,
            Self::SealedReveal(r) => r.outer,
        }
    }
    fn signed(&self) -> Option<&Key> {
        match self {
            Self::External(k) => Some(k),
            Self::SealedReveal(r) => Some(&r.inner),
            _ => None,
        }
    }
}
struct SignedBlock([TransactionEntrypoint; 3]);
impl SignedBlock {
    fn external_entrypoints_slice(&self) -> &[TransactionEntrypoint] { &self.0 }
}
mod tx {
    use super::*;
    // Preparation covers these exact rows, never another equal-valued key.
    pub struct BlockInputsChecked<'a>(pub &'a SignedBlock);
    impl BlockInputsChecked<'_> {
        pub fn covers(&self, k: &Key) -> bool {
            self.0.0.iter().filter_map(TransactionEntrypoint::signed)
                .any(|v| std::ptr::eq(v, k))
        }
    }
}
struct Identities { entrypoint_hash: Key }
struct PreparedSigned<'a>(&'a Key);
impl PreparedSigned<'_> {
    fn block_input_identities(&self, checked: &tx::BlockInputsChecked<'_>) -> Option<Identities> {
        checked.covers(self.0).then_some(Identities { entrypoint_hash: *self.0 })
    }
}
struct PreparedBlockTransaction<'a> { signed: Option<PreparedSigned<'a>> }
"""

DRIVER = r"""
fn row(kind: usize) -> TransactionEntrypoint {
    use TransactionEntrypoint::*;
    match kind {
        0 => External(1),
        1 => SealedReveal(Reveal { outer: 2, inner: 3 }),
        2 => SealedCommitment(4),
        3 => AnonymousBallot(5),
        _ => unreachable!(),
    }
}

fn main() -> io::Result<()> {
    assert_eq!(usize::BITS, 64);
    let history = BTreeMap::from([(1, 2), (2, 4), (3, 5), (4, 1), (5, usize::MAX - 1)]
        .map(|(k, v)| (k, Value::new(v).unwrap())));
    let mut out = io::BufWriter::new(io::stdout().lock());
    for latest in [0, 1, 4, usize::MAX] {
        for undo in [false, true] {
            for mask in 0..8usize {
                let tip = Value::new(latest).map(|height| BlockInfo {
                    height,
                    transactions: (1..=3).filter(|&k| mask & (1 << (k - 1)) != 0).collect(),
                });
                let view = View { latest: tip.as_ref(), history: &history, undo };
                for i in 0..4 {
                    for j in 0..4 {
                        for k in 0..4 {
                            let block = SignedBlock([i, j, k].map(row));
                            let checked = tx::BlockInputsChecked(&block);
                            let prepared: Vec<_> = block.0.iter()
                                .filter_map(TransactionEntrypoint::signed)
                                .map(|key| PreparedBlockTransaction { signed: Some(PreparedSigned(key)) })
                                .collect();
                            let (signed, carriers) =
                                committed_transaction_heights(&block, &prepared, &view, &checked);
                            write!(out, "{latest} {} {mask} {i} {j} {k}", u8::from(undo))?;
                            for h in signed.into_iter().chain(carriers) {
                                write!(out, " {}", h.map_or(0, Value::get))?;
                            }
                            writeln!(out)?;
                        }
                    }
                }
            }
        }
    }
    out.flush()
}
"""


def source():
    """Extract whole declarations, without rewriting signatures or bodies."""
    return "\n".join((TYPES, rust_item(CUT)[2], rust_item(HEIGHTS)[2], DRIVER))


def rust_rows(directory: Path):
    path = directory / "block_replay.rs"
    binary = directory / "block_replay"
    path.write_text(source(), encoding="utf-8")
    subprocess.run(
        ["rustc", "--edition=2024", "-Dwarnings", str(path), "-o", str(binary)],
        cwd=ROOT, check=True, timeout=1200,
    )
    return subprocess.check_output([binary], text=True, timeout=120).splitlines()


def lean_rows():
    return subprocess.check_output(
        ["lake", "env", "lean", "--run", CLI], cwd=LEAN, text=True, timeout=1200,
    ).splitlines()


def expected_rows():
    """Independent finite table using one projection per transaction kind."""
    history = {1: 2, 2: 4, 3: 5, 4: 1, 5: MAX - 1}
    for tip, undo, mask in product((0, 1, 4, MAX), range(2), range(8)):
        heights = {k: h if h < tip else 0 for k, h in history.items()}
        if not undo:
            heights.update({1 + bit: tip for bit in range(3) if mask & (1 << bit)})
        for kinds in product(range(4), repeat=3):
            signed = [heights[(1, 3)[i]] for i in kinds if i < 2]
            carriers = [heights[(1, 2, 4, 5)[i]] for i in kinds]
            yield " ".join(map(str, (tip, undo, mask, *kinds, *signed, *carriers)))


def compare(rust, lean):
    for label, rows in (("Rust", rust), ("Lean", lean)):
        if len(rows) != COUNT:
            raise ValueError(f"{label} produced {len(rows)} rows, expected {COUNT}")
    for line, (expected, compiled, checked) in enumerate(zip(expected_rows(), rust, lean), 1):
        if compiled != expected or checked != expected:
            raise ValueError(
                f"Block replay mismatch on row {line}\n"
                f"Expected {expected}\nRust     {compiled}\nLean     {checked}"
            )


def main():
    with tempfile.TemporaryDirectory(prefix="fastpq-block-") as work:
        compare(rust_rows(Path(work)), lean_rows())
    print(f"Matched {COUNT} block membership and replay projections.")


if __name__ == "__main__":
    main()
