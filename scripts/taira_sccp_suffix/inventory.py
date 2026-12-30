#!/usr/bin/env python3
"""Offline comparison of the 22416 replay with the retained snapshot inventory.

Requires Python 3.11+, the pinned controller inventory JSON, and the aggregate
JSON from rules.py with all four successors, public observations and witnesses.
No network, environment overrides, node, private keys or file writes.
"""
import argparse
import json
from pathlib import Path
import runpy

RULES = runpy.run_path(str(Path(__file__).with_name("rules.py")))
require = RULES["require"]
INVENTORY = "9f25d7f9073e99646d4004d9877c3e672f0b01b0e28c757a789e14ed3fddc625"
REPLAY = "d1b5693c53a811e0f197d19eba5c262d171395e852a79b32123ff55d7a13b33b"


def compare(inventory, replay):
    """Check the independent base, tip, row count and both ordered inventories."""
    cut = inventory["cuts"][-1]
    require(inventory["state"] == "retained_donors_compared")
    require(cut["height"] == replay["height"] == 22416)
    require(cut["tip"] == replay["last_header"] == RULES["HEADERS"][-1])
    require(replay["live_authority"] is False and replay["v2_validator_rules_verified"] is False)
    audit = replay["native_audit"]
    require(audit["witnessed_rows"] == 4 and audit["witness_sha256"] == RULES["WITNESS"])
    require(audit["prepared_set_frames"] == replay["distinct_epochs"] == 446)
    require(inventory["ton_testnet"] == {
        "client_sha256": replay["computed_client_sha256"],
        "count": replay["distinct_epochs"],
        "sets_sha256": audit["set_inventory_sha256"],
        "entries_sha256": audit["snapshot_entry_inventory_sha256"],
    })
    return {
        "height": cut["height"], "header": cut["tip"],
        "retained_payload_sha256": cut["payload_sha256"],
        "inventory_sha256": INVENTORY, "replay_sha256": REPLAY,
        "matched": inventory["ton_testnet"],
        "keyed_set_witnesses": 3, "keyed_client_witnesses": 1,
        "snapshot_signatures_reverified_here": False,
        "v2_validator_rules_verified": False, "live_authority": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inventory", type=Path, required=True)
    parser.add_argument("--replay", type=Path, required=True)
    args = parser.parse_args()
    try:
        inventory = json.loads(RULES["pinned"](args.inventory, INVENTORY))
        replay = json.loads(RULES["pinned"](args.replay, REPLAY))
        print(json.dumps(compare(inventory, replay), sort_keys=True, indent=2))
    except (KeyError, OSError, ValueError):
        parser.exit(1, "TON inventory or archived replay refused\n")


if __name__ == "__main__":
    main()
