#!/usr/bin/env python3
"""Show the price of transactions on Taira, or set it.

"bytes" raises the price per byte when the ledger grows too fast. "races" sets the prices of block 1 again. This runs on
the Mac with the client file of the SCCP operator, through a tunnel to one validator. Without `--send` it reads the
ledger and sends nothing.

It writes the whole fee table of the founding script, not a difference, so it can be repeated without harm. The price
counts from the next block on.
"""

from __future__ import annotations

import argparse
from decimal import Decimal, InvalidOperation
import json
from pathlib import Path
import shlex
import subprocess
import sys
import tomllib

from taira_constants import CHAIN_ID, canonical_network_id
from taira_deploy_genesis import FEES


NAME = "root_fees_v1"
LABELS = {"base_fee": "per transaction", "per_byte_fee": "per byte", "per_instruction_fee": "per instruction",
          "per_gas_unit_fee": "per unit of work"}
# SORA Cars and its wallet never pay more for one action of a race. `STOCK_RACE_FEE_CAP` in the program is the same.
RACE_CAP = Decimal("0.0125")
# For the examples: the name, the bytes, the instructions and the units of work of one transaction.
EXAMPLES = (("a transaction of 1,000 bytes", 1_000, 1, 1_000), ("one of 10,000 bytes", 10_000, 1, 1_000),
            ("one of 524,288 bytes", 524_288, 1, 1_000))
# What an operator reads before the price per byte changes.
RACES = (
    "Races while this price holds:",
    "- The game and its wallet pay at most {cap} XOR for one action, so open races cannot go on in the normal way. Their "
    "time limits go on.",
    "- Close the entry to new races first. Set the prices of block 1 again as soon as the ledger allows it.",
    "- Stakes stay on the ledger. Races that are settled, or only wait for it, can be paid out later.",
    "- The notes for operators say more. Read them before you send this.",
)


def _client(path: Path) -> tuple[str, str]:
    """The network and the address in a client file. Its key is for the program only."""
    try:
        config = tomllib.loads(path.read_text("utf-8"))
        network = canonical_network_id(
            config.get("network_id") or (path.parent / config["network_id_file"]).read_text("utf-8").strip())
        address = config["torii_url"]
    except (OSError, ValueError, KeyError, TypeError) as error:
        raise ValueError(f"cannot use the client file {path}: {type(error).__name__}") from None
    if config.get("chain") != CHAIN_ID or not isinstance(address, str):
        raise ValueError(f"the client file {path} does not belong to a Taira network")
    return network, address


def _ask(iroha: Path, client: Path, *words: str, text: str | None = None) -> subprocess.CompletedProcess:
    return subprocess.run([str(iroha), "--machine", "--config", str(client), *words], input=text or "", text=True,
                          capture_output=True, timeout=360)


def _reason(child: subprocess.CompletedProcess) -> str:
    lines = [line.strip() for line in (child.stderr or "").splitlines() if line.strip()]
    return lines[-1][:500] if lines else f"exit code {child.returncode}"


def read_fees(iroha: Path, client: Path) -> dict:
    """The fee parameter that counts now, with its four prices checked."""
    child = _ask(iroha, client, "ledger", "parameter", "list", "all")
    if child.returncode:
        raise ValueError(f"cannot read the parameters of the network: {_reason(child)}")
    try:
        found = json.loads(child.stdout)["custom"][NAME]
        prices = {name: Decimal(found["payload"][name]) for name in LABELS}
    except (ValueError, KeyError, TypeError, InvalidOperation):
        raise ValueError("the network has no fees in the form that this release knows") from None
    if found.keys() != {"id", "payload"} or found["id"] != NAME or any(
            not price.is_finite() or price < 0 for price in prices.values()):
        raise ValueError("the network has no fees in the form that this release knows")
    return found


def with_fees(found: dict, choice: str) -> dict:
    """The same parameter with the four prices of `choice`. Everything else in it stays as it is."""
    return {**found, "payload": {**found["payload"], **FEES[choice]}}


def cost(payload: dict, size: int, instructions: int, gas: int) -> Decimal:
    base, per_byte, per_instruction, per_gas = (Decimal(payload[name]) for name in LABELS)
    return base + per_byte * size + per_instruction * instructions + per_gas * gas


def describe(now: dict, then: dict) -> list[str]:
    """Both tables and what a transaction costs with them, in XOR."""
    def number(value: Decimal) -> str:
        return f"{value:.9f}".rstrip("0").rstrip(".")
    rows = [("", "now", "then")]
    rows += [(label, *(number(Decimal(table["payload"][name])) for table in (now, then))) for name, label in LABELS.items()]
    rows += [(name, *(number(cost(table["payload"], *work)) for table in (now, then))) for name, *work in EXAMPLES]
    return [f"{name:<30}{before:>16}{after:>16}" for name, before, after in rows]


def run(args: argparse.Namespace) -> int:
    network, address = _client(args.client)
    if args.send and args.network != network:
        raise ValueError(f"--send needs --network {network}, the network of this client file")
    now = read_fees(args.iroha, args.client)
    then = with_fees(now, args.fees)
    print(f"Network {network} at {address}. Prices in XOR:\n")
    print("\n".join(describe(now, then)) + "\n")
    if now == then:
        print("The network has these prices already. Nothing was sent.")
        return 0
    if Decimal(then["payload"]["per_byte_fee"]) > 0:
        print("\n".join(RACES).format(cap=RACE_CAP) + "\n")
    text = json.dumps({"Custom": then}, ensure_ascii=False)
    # The program reads the new parameter here in the same way, but it only prints the instruction.
    child = _ask(args.iroha, args.client, "--emit-instructions", "ledger", "parameter", "set", text=text)
    if child.returncode:
        raise ValueError(f"the program does not accept the new prices: {_reason(child)}")
    if not args.send:
        print("NOTHING WAS SENT. The same command with these words at the end sends it:\n"
              f"  --send --network {shlex.quote(network)}")
        return 0
    child = _ask(args.iroha, args.client, "--fee-payer", "authority", "ledger", "parameter", "set", text=text)
    # The answer can get lost when the change was made, so only the ledger decides.
    found = read_fees(args.iroha, args.client)
    if found == then:
        print("The new prices are on the ledger. They count from the next block on.")
        return 0
    if found != now:
        raise ValueError("somebody else has changed the fees at the same time. Run this again without --send")
    raise ValueError("the old prices still count. Run this again without --send before you repeat it. "
                     f"The program says: {_reason(child)}")


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--client", type=Path, required=True, help="client file of the SCCP operator, with a tunnel as torii_url")
    parser.add_argument("--iroha", type=Path, required=True, help="the iroha program of the release that runs")
    parser.add_argument("--fees", choices=sorted(FEES), default="bytes",
                        help='"bytes" raises the price per byte, "races" sets the prices of block 1 again')
    parser.add_argument("--send", action="store_true", help="send the change. It needs --network")
    parser.add_argument("--network", help="the network that the change is for, so that it reaches no other one")
    args = parser.parse_args(argv)
    try:
        return run(args)
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        # A time limit says nothing about what the network did with the change.
        text = "the program did not answer in time" if isinstance(error, subprocess.TimeoutExpired) else str(error)
        print(f"STOPPED: {text}", file=sys.stderr)
        if args.send:
            print("Run the command without --send to see which prices count now.", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
