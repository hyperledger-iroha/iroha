#!/usr/bin/env python3
"""Check the pinned Stock replay release from any directory using Python 3.11+.

Run without arguments to detect drift. After reviewing a new consensus candidate,
use --write to replace its descriptor and JavaScript profile identifier together.
The check uses the checkout containing this script and requires no network access.
"""
import argparse
import hashlib
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
DESCRIPTOR = ROOT / "crates/iroha_data_model/src/game/stock_profile_v1.txt"
REGISTRY = ROOT / "javascript/iroha_js/src/noritoGameRegistry.js"
SOURCES = (
    "crates/iroha_data_model/src/game.rs",
    "crates/iroha_data_model/src/game/stock.rs",
    "crates/iroha_data_model/src/game_resources.rs",
    "crates/iroha_data_model/src/isi/game.rs",
    "crates/iroha_data_model/src/execution_proofs.rs",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs",
    "crates/iroha_core_privacy/src/execution_proofs/race.rs",
    "crates/iroha_core_privacy/src/execution_proofs/environment.rs",
    "crates/iroha_core_privacy/src/execution_proofs/proof.rs",
    "crates/iroha_execution_stark/src/games/race_v1_roads.rs",
    "crates/iroha_core/src/smartcontracts/isi/game.rs",
    "crates/iroha_core/src/smartcontracts/isi/game_items.rs",
    "crates/iroha_core/src/smartcontracts/isi/game_resources.rs",
    "crates/iroha_core/src/gas.rs",
)


def identifier(data: bytes) -> str:
    """Return the Iroha-marked 32-byte prefix of a SHA3-384 digest."""
    raw = bytearray(hashlib.sha3_384(data).digest()[:32])
    raw[-1] |= 1
    return raw.hex()


def descriptor(root: Path) -> bytes:
    lines = [
        "sora-cars/iroha/stock/replay/v1",
        "SCP1 ML-DSA-65 SHA3-384 public-input-replay terminal-tick",
        "8 slots 1350 batches 6 ticks 6 control bits",
        "sha3-384 (source bytes, paths relative to workspace root)",
    ]
    for name in SOURCES:
        digest = hashlib.sha3_384((root / name).read_bytes()).hexdigest()
        lines.append(f"{digest}  {name}")
    return ("\n".join(lines) + "\n").encode("ascii")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="publish reviewed source pins locally")
    args = parser.parse_args()
    body = descriptor(ROOT)
    profile = identifier(body)
    app = identifier(b"sora-cars/iroha/stock/v1")
    registry = REGISTRY.read_text(encoding="utf-8")
    if f'export const STOCK_APPLICATION_ID_V1 = "{app}";' not in registry:
        raise SystemExit("Unexpected Stock application identifier")
    updated, count = re.subn(
        r'export const STOCK_REPLAY_PROFILE_ID_V1 = "[0-9a-f]{64}";',
        f'export const STOCK_REPLAY_PROFILE_ID_V1 = "{profile}";',
        registry,
    )
    if count != 1:
        raise SystemExit("Expected exactly one SDK Stock profile pin")
    if args.write:
        DESCRIPTOR.write_bytes(body)
        REGISTRY.write_text(updated, encoding="utf-8")
    elif not DESCRIPTOR.exists() or DESCRIPTOR.read_bytes() != body or updated != registry:
        raise SystemExit("Stock source or SDK mismatch. Review the release before changing its pins.")
    print(f"Stock replay v1 {profile}")


if __name__ == "__main__":
    main()
