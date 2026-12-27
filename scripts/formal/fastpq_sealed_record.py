#!/usr/bin/env python3
"""Replay the native pending record and StatePath over the covered signed transfer."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from fastpq_ledger_reveal import FIXTURE, wire, libraries
from fastpq_manifest_replay import ROOT, TOOLS, build_output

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
