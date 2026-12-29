#!/usr/bin/env python3
"""Replay the native pending record and StatePath over the covered signed transfer."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from fastpq_ledger_reveal import FIXTURE, wire, libraries
from fastpq_manifest_replay import ROOT, build_output

TX = ROOT / "crates/iroha_core/src/tx.rs"
RUST = r"""
//! Compare pending commitment records against the canonical Rust writer and reader.
use std::{num::NonZeroU64, str::FromStr};
use iroha_model_base::state_path::StatePath;
use iroha_version::codec::DecodeVersioned;
use iroha_data_model::transaction::{SignedTransaction, signed::{
    SealedTransactionCommitmentPayload, try_compute_sealed_transaction_commitment
}};

RECORD_AND_PATH

fn main() {
    let tx = SignedTransaction::decode_all_versioned(include_bytes!("tx.bin")).unwrap();
    tx.verify_signature().unwrap();
    let id = tx.network_id().unwrap();
    for (tag, after, deadline, nonce, height, index) in [
        (0, 2u64, 7u64, None, 1u64, 0u64),
        (7, 1, 1, NonZeroU64::new(1), 1, 1),
        (255, u64::MAX - 1, u64::MAX, NonZeroU64::new(u64::MAX), u64::MAX - 2, 0x1234567890abcdef),
    ] {
        let commitment = try_compute_sealed_transaction_commitment(id, &tx, [tag;32], deadline).unwrap();
        let path = sealed_commitment_state_key(&commitment);
        assert_eq!(StatePath::canonical_validation_scratch_bytes(path.as_ref()), 0);
        let item = PendingSealedTransactionCommitment {
            payload: SealedTransactionCommitmentPayload::new(
                *id, tx.authority().clone(), commitment, after, deadline, nonce,
            ),
            commit_height: height,
            commit_index: index,
        };
        let frame = norito::to_bytes(&item).unwrap();
        assert_eq!(norito::encode_canonical(&item).unwrap(), frame);
        let decoded: PendingSealedTransactionCommitment = norito::decode_from_bytes(&frame).unwrap();
        assert_eq!(norito::to_bytes(&decoded).unwrap(), frame);
        assert_eq!(item.payload, decoded.payload);
        assert_eq!(item.commit_height, decoded.commit_height);
        assert_eq!(item.commit_index, decoded.commit_index);
        for i in [6, 31, 39, 40, frame.len()-1] {
            let mut bad = frame.clone();
            bad[i] ^= 1;
            assert!(norito::decode_from_bytes::<PendingSealedTransactionCommitment>(&bad).is_err());
        }
        assert!(norito::decode_from_bytes::<PendingSealedTransactionCommitment>(&frame[..frame.len()-1]).is_err());
        let mut trailing = frame.clone();
        trailing.push(0);
        assert!(norito::decode_from_bytes::<PendingSealedTransactionCommitment>(&trailing).is_err());
        println!("{} {}", path, hex::encode(&frame));
    }
}
"""


def source(text: str) -> str:
    """Copy the exact declaration, derives, state-key prefix and key constructor."""
    name = "struct PendingSealedTransactionCommitment {"
    end = "fn sealed_commitment_state_key("
    if text.count(name) != 1 or text.count(end) != 1:
        raise ValueError("ambiguous pending record declaration")
    start = text.rindex("#[derive(", 0, text.index(name))
    block = text[start:text.index("\n}", text.index(end)) + 2]
    if '#[norito_schema(name = "iroha_core::tx::PendingSealedTransactionCommitment")]' not in block:
        raise ValueError("missing pending record owner")
    return RUST.replace("RECORD_AND_PATH", block)


def generate(deps: Path, folder: Path) -> str:
    """Compile the private owner against the current checkout's library artifacts."""
    flags = libraries(deps)
    for name in ("hex", "iroha_model_base"):
        files = list(deps.glob(f"lib{name}-*.rlib"))
        if len(files) != 1:
            raise ValueError(f"expected one library for {name}")
        flags.extend(["--extern", f"{name}={files[0].resolve()}"])
    unit = folder / "record.rs"
    binary = folder / "record"
    unit.write_text(source(TX.read_text()))
    (folder / "tx.bin").write_bytes(wire(FIXTURE.read_text()))
    build_output(["rustc", "--edition=2024", *flags, str(unit), "-o", str(binary)])
    return subprocess.check_output([binary], text=True)


LEAN = r'''import FastpqSealedRecord
open Fastpq.Security
open Fastpq.Security.SealedRecord
open Fastpq.Security.NoritoProof (Bytes)

private def insist (ok : Bool) (msg : String) : IO Unit :=
  unless ok do throw (IO.userError msg)

private def sample (wire : Bytes) (tag : UInt8) (first last : UInt64)
    (nonce : Option UInt64) (height index : UInt64) : IO Unit := do
  let some e := SignedWire.decode wire | throw (IO.userError "bad wire")
  let some term := PayloadWire.parse e.payload | throw (IO.userError "bad payload")
  let salt := Vector.replicate 32 tag
  let k := LedgerReveal.compute term.network wire salt last
  let p : Pending := ⟨term.network,term.authority,k,first,last,nonce,height,index⟩
  let frame := encode p
  let path := String.ofList ((key k).map fun x => Char.ofNat x.toNat)
  insist (decode frame == some p) "record did not round-trip"
  let w := store (fun _ => none) p
  let x : LedgerReveal.Input := ⟨k,wire,salt,k⟩
  let hit := (LedgerReveal.project x last (lookup w k true .ready)).bind LedgerHistory.aliasKey
  insist (hit == some (LedgerHistory.signed e.payload)) "stored alias did not match"
  let .deferred := lookup w k false .ready | throw (IO.userError "refused decode")
  let .missing := lookup (fun _ => none) k false .ready | throw (IO.userError "absent key")
  for i in [6,31,39,40,frame.length-1] do
    let bad := frame.set i (frame[i]! ^^^ 1)
    let .deferred := lookup (fun _ => some bad) k true .ready
      | throw (IO.userError "changed frame did not defer")
  insist (decode (frame.take (frame.length-1))).isNone "short frame"
  insist (decode (frame ++ [0])).isNone "trailing byte"
  IO.println s!"{path} {PaymentDigest.hex frame}"

#eval (do
  let wire := (← IO.FS.readBinFile "tx.bin").data.toList
  sample wire 0 2 7 none 1 0
  sample wire 7 1 1 (some 1) 1 1
  sample wire 255 (2^64-2) (2^64-1) (some (2^64-1)) (2^64-3) 0x1234567890abcdef : IO Unit)
'''


def validate(output: str) -> None:
    """Check enough shape and diversity to reject missing or duplicated oracle results."""
    rows = output.splitlines()
    if len(rows) != 3 or len(set(rows)) != 3:
        raise ValueError("incomplete pending records")
    for row, size in zip(rows, (205, 214, 214), strict=True):
        key, raw = row.split()
        frame = bytes.fromhex(raw)
        if (len(frame) != size or frame[39] != 2 or frame[:6] != b"NRT0\0\0" or
                int.from_bytes(frame[23:31], "little") != size - 40):
            raise ValueError("bad pending record frame")
        # Header, two-byte payload length, 32-byte network and 58-byte account.
        offset = 40 + 2 + 33 + 59
        if frame[offset] != 32 or key != "sealed_tx_commitment_" + frame[offset + 1:offset + 33].hex():
            raise ValueError("commitment key does not match frame")


def compare(deps: Path, out: Path | None = None) -> None:
    """Match both complete frames and the StatePath strings at three boundary cases."""
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        rust = generate(deps, folder)
        validate(rust)
        sample = folder / "Replay.lean"
        sample.write_text(LEAN)
        result = subprocess.run(["lean", str(sample)], capture_output=True, cwd=folder, text=True)
        if result.returncode:
            raise RuntimeError(result.stdout + result.stderr)
        validate(result.stdout)
        if result.stdout != rust:
            raise ValueError("canonical records disagree with Rust")
        if out is not None:
            out.write_text(rust)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--deps", type=Path, required=True)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if not os.environ.get("LEAN_PATH"):
        parser.error("use the payment runner's LEAN_PATH")
    compare(args.deps, args.output)
    print("Matched 3 StatePaths and canonical pending records, including 21 malformed frame refusals.")


if __name__ == "__main__":
    main()
