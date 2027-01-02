#!/usr/bin/env python3
"""Bring the runtime steps that block 1 has planned into force, one at a time, or show where they stand.

`run` starts on the Mac. It asks the validators on their own machine, so no key of theirs leaves it. The confirmations
and the small transactions go out with the client file of the clock account, through a tunnel to one validator. Without
`--send` it reads the network and sends nothing. It can be stopped and started again at any time.

For each step it does this, and begins with the next one only when all four validators report the step as active:

1. Small transactions carry the chain to the height of the step, because a block comes only when there is work.
2. It reads every block after block 1. They may hold nothing but these transactions and those of the installation.
3. All four validators sign that their program can take the step. Nothing is sent before all four have signed.
4. It sends the four confirmations together and waits until the step is active.

It writes what was planned and what became active into one public file. `status` reads the same at the validators and
compares it with that file. It needs nothing but Python and the `iroha` program of the release. Its exit codes are 0 if
every step is active at all four validators, 3 if not, and 1 if it cannot tell.
"""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import time
import tomllib
import urllib.error
import urllib.request


SCHEMA = "iroha.taira.race-steps.v1"
PARAMETER = "runtime_upgrade_to_keyed_v1"
SEATS = 4
NOT_YET = 3
FIELDS = ("predecessor", "successor", "qualification", "effective_height")
# The status command runs without the installer modules. Keep its field names
# in lockstep with RACE_PLACES and compare the entire plan to block 1.
PLAN_FIELDS = {
    "kernel": ("kernel_height", "kernel_qualification", "kernel_selection"),
    "cutover": ("cutover_height", "cutover_qualification", "keyed_selection"),
    "lifecycle": ("stock.lifecycle_height", "stock.lifecycle_qualification", "stock.lifecycle_selection"),
    "start": ("stock.start_height", "stock.start_qualification", "stock.start_selection"),
    "race_cutover": ("stock.cutover_height", "stock.cutover_qualification", "stock.cutover_selection"),
    "retire": ("stock.retire.height", "stock.retire.qualification", "stock.retire.selection"),
}
# A validator does not sign for a step while a move of stored data before it is unfinished. It answers with this text.
NOT_READY = re.compile(r"migration_not_ready migration=([0-9a-f]{64}) status=([A-Za-z]+) height=([0-9]+|-)(?![0-9])")
WRONG_ORDER = "migration_predecessor_mismatch"
# It has not finished its own check and wants to be asked again.
ASK_AGAIN = "transaction_admission_deferred"
# The one state of the move that can still turn into the one that the step needs. Any other state stops the command.
MOVES = {"race_cutover": "Running", "retire": "CutOver"}
# The step that brings the part of the program that moves stored data. Until it is active, a validator gives exactly this
# answer for every step behind it, in place of its support.
ENGINE = "lifecycle"
NO_ENGINE = "Iroha invariant violation: runtime transition requires unimplemented migration execution"
# The program of the validators must have this check, and its source shows it.
CHECK = "crates/iroha_core/src/runtime/attestation.rs"
CHECK_TEXTS = ('#[error("migration_not_ready migration={migration} status={status} height={height}")]',
               '#[error("migration_predecessor_mismatch migration={0}")]')
CHECK_STATES = {"Absent", "Running", "Complete", "CutOver", "Drained", "Faulted", "StaleWrite", "Replaced"}
# The least time between two small transactions, and the longest wait for a block after one, in seconds.
PAUSE = 5
BLOCK_SECONDS = 180
# The explorer may use only so much memory for one page, and block 1 alone is large. A page with it and 23 other blocks
# was refused with 429, "Reached the limit of parallel queries", however often one asked (trial of 2 January 2027).
PAGE_ROWS = 8
# A validator answers 503 for its status while a block holds its state. It is asked so many times, one second apart.
BUSY_LOOKS = 15
# How long the command waits for a state that has to come by itself. Whichever limit is reached first stops it.
WAIT_BLOCKS = 100
WAIT_SECONDS = 1800
# Without the variables of a shell, since the program would take an address or a key from them.
KEEPALIVE = "iroha.chain.keepalive.v1"
PLAIN = {"PATH": "/usr/bin:/bin"}
HEX = "(?<![0-9A-Fa-f])[0-9A-Fa-f]{64}(?![0-9A-Fa-f])"


def _need(condition, message: str) -> None:
    if not condition:
        raise ValueError(message)


def _reason(text: str) -> str:
    """The end of what a program said, in one line."""
    return " ".join(text.split())[-500:] or "no message"


def _attestation_error(text: str) -> tuple[str, str]:
    """Read the HTTP failure from one CLI error, either directly or as a cause."""
    try:
        error = json.loads(text)["error"]
        prefix = "Failed to attest runtime upgrade: "
        failure, = {part.removeprefix(prefix) for part in [error["message"], *error["causes"]]
                    if part.startswith(prefix)}
        for status, code in (("400 Bad Request ", "query_validation_failed"),
                             ("503 Service Unavailable ", ASK_AGAIN)):
            if failure.startswith(status):
                body = json.loads(failure.removeprefix(status))
                if body["code"] == code and isinstance(body["message"], str):
                    return code, body["message"]
    except (ValueError, TypeError, KeyError, AttributeError):
        pass
    return "", ""


class Host:
    """What is asked where the validators run, with the keys and the programs that lie there."""

    def __init__(self, attempt: str, bin_dir: str, base_port: int):
        self.attempt, self.iroha = Path(attempt), Path(bin_dir) / "iroha"
        self.ports = [base_port + seat for seat in range(SEATS)]
        _need(self.attempt.is_absolute() and self.iroha.is_absolute(), "the folders must be absolute paths")

    def ask(self, seat: int, *words: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [str(self.iroha), "--machine", "--config", str(self.attempt / "clients/runtime-client.toml"),
             "--operator-private-key-file", str(self.attempt / "operator.key"), *words],
            env=PLAIN | {"TORII_URL": f"http://127.0.0.1:{self.ports[seat]}/"}, input="", text=True,
            capture_output=True, timeout=60)

    def tell(self, seat: int, *words: str) -> dict:
        child = self.ask(seat, "ops", "runtime", *words)
        _need(child.returncode == 0, _reason(child.stderr))
        return json.loads(child.stdout)

    def height(self, seat: int) -> tuple[int, str]:
        request = urllib.request.Request(f"http://127.0.0.1:{self.ports[seat]}/status",
                                         headers={"Accept": "application/json"})
        for left in reversed(range(BUSY_LOOKS)):
            try:
                with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(request, timeout=10) as answer:
                    status = json.loads(answer.read(4_000_000))
                break
            except urllib.error.HTTPError as error:
                with error:
                    _need(error.code == 503 and left, f"HTTP {error.code} for its status")
                time.sleep(1)
        _need(type(status["blocks"]) is int and status["blocks"] > 0, "it has no block yet")
        return status["blocks"], status["build"]["git_commit_sha"]

    def seat(self, seat: int) -> dict:
        height, commit = self.height(seat)
        listing, release = self.tell(seat, "upgrade", "list"), self.tell(seat, "release")
        rows = []
        for item in listing["items"]:
            record, change = item["record"], item["record"]["change_set"]
            notice = record["notice"]
            rows.append({
                "id_hex": item["id_hex"], "network_id": change["network"],
                **{name: change[name] for name in FIELDS},
                "state": record["status"]["kind"], "height": record["status"].get("content"),
                "end": change["effective_height"] + record["support_window_blocks"],
                "due_ms": max(record["proposed_ms"] + notice["ms"],
                              record["approved_ms"] + notice["approval_cushion_ms"]),
                "definitions": sorted(set(re.findall(HEX, json.dumps(change["transitions"])))),
                "confirmed": [[row["attestation"][name]
                               for name in ("validator", "change_set", "predecessor", "successor")]
                              for row in record["attestations"]],
            })
        return {"height": height, "commit": commit, "release": release["release_digest_hex"],
                "current_support": release.get("selection"), "scheduled_support": release.get("scheduled"),
                "selection": listing["selection_id_hex"], "committee": listing["committee"], "steps": rows}

    def each(self, what) -> list:
        def one(seat):
            try:
                return what(seat)
            except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError) as error:
                text = f"{type(error).__name__}: {error}"
                raise ValueError(f"validator {seat + 1} gives no usable answer: {text}") from None
        with ThreadPoolExecutor(SEATS) as pool:
            return list(pool.map(one, range(SEATS)))

    def founding_plan(self) -> dict:
        """Read only public founding material, even on the status path."""
        network = self.attempt / "network"
        # Before the signature the file with the network holds another one.
        _need((network / "genesis.signed.nrt").is_file(), "genesis is not signed yet")
        genesis = json.loads((network / "genesis.json").read_text("utf-8"))
        return {"network_id": (network / "genesis.expected_hash").read_text("utf-8").strip(),
                "plan": genesis["transactions"][0]["parameters"]["custom"][PARAMETER]["payload"]}

    def facts(self) -> dict:
        torii = tomllib.loads((self.attempt / "configs/peer0.toml").read_text("utf-8"))["torii"]
        return {**self.founding_plan(),
                "accounts": [torii["account_onboarding"]["authority"], torii["faucet"]["authority"]],
                "canary": (self.attempt / "canary-key/public.key").read_text("utf-8").strip()}

    def sign(self, seat: int, change: str) -> dict:
        """Let one validator sign for a step. This sends nothing."""
        child = self.ask(seat, "--emit-instructions", "ops", "runtime", "upgrade", "attest", "--id", change)
        if child.returncode:
            return {"refused": (child.stdout + "\n" + child.stderr)[-8000:]}
        return {"signed": json.loads(child.stdout)}

    def answer(self, request: dict):
        return {"look": lambda: self.each(self.seat),
                "heights": lambda: [height for height, _ in self.each(self.height)],
                "facts": self.facts, "sign": lambda: self.sign(request["seat"], request["id"])}[request["do"]]()


def serve(place: dict, request: dict) -> str:
    """One question to the validators, as text, so that it can also be asked over a fixed SSH route."""
    try:
        return json.dumps({"answer": Host(**place).answer(request)})
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        return json.dumps({"error": str(error) if type(error) is ValueError else f"{type(error).__name__}: {error}"})


def compare(steps: list[dict], network: str, seats: list[dict], *, more: bool = False) -> list[dict]:
    """Every planned step with its state at all four validators. `more` allows later steps of other origin behind them."""
    _need(len(seats) == SEATS, "not all validators have answered")
    for number, seat in enumerate(seats, 1):
        count = len(seat["steps"])
        _need(count == len(steps) or more and count > len(steps),
              f"validator {number} has {count} steps, and genesis has planned {len(steps)}")
    result = []
    for place, step in enumerate(steps):
        rows = [seat["steps"][place] for seat in seats]
        for number, row in enumerate(rows, 1):
            _need(row["network_id"] == network, f"validator {number} belongs to another network")
            _need(all(row[name] == step[name] for name in FIELDS) and row["id_hex"] == rows[0]["id_hex"]
                  and step.get("id_hex") in (None, row["id_hex"]),
                  f"step {step['name']} at validator {number} is not the one that genesis has planned")
        states = {(row["state"], row["height"]) for row in rows}
        state, height = states.pop() if len(states) == 1 else ("differs", None)
        if state == "Activated":
            _need(type(height) is int and height >= step["effective_height"],
                  f"step {step['name']} has a height that is not possible")
        result.append({**rows[0], "name": step["name"], "state": state, "height": height,
                       "lost": [row["state"] for row in rows if row["state"] not in ("Scheduled", "Activated")]})
    return result


def record(steps: list[dict], network: str, foundation: str, states: list[dict] | None = None) -> dict:
    """The public file: each step as it was planned and as it stands on the chain."""
    rows = []
    for place, step in enumerate(steps):
        state = states[place] if states else None
        active = bool(state) and state["state"] == "Activated"
        rows.append({"name": step["name"], "id_hex": state["id_hex"] if state else None,
                     **{name: state[name] if active else None for name in FIELDS[:3]},
                     "effective_height": step["effective_height"],
                     "activated_height": state["height"] if active else None,
                     "planned": {name: step[name] for name in FIELDS}})
    return {"schema": SCHEMA, "network_id": network, "foundation": foundation,
            "complete": all(row["activated_height"] is not None for row in rows), "steps": rows}


def read_record(path: Path) -> dict:
    """The public file with its planned steps in the form that `compare` takes."""
    try:
        document = json.loads(path.read_text("utf-8"))
        rows = [{"name": row["name"], "id_hex": row["id_hex"], **{name: row["planned"][name] for name in FIELDS}}
                for row in document["steps"]]
        _need(document["schema"] == SCHEMA and rows and isinstance(document["network_id"], str), "other form")
        for before, row in zip([document["foundation"], *(row["successor"] for row in rows)], rows):
            _need(row["predecessor"] == before and type(row["effective_height"]) is int, "other form")
    except (ValueError, KeyError, TypeError):
        raise ValueError(f"{path} is not the file of the steps") from None
    return {**document, "steps": rows}


def status(args: argparse.Namespace) -> int:
    document = read_record(args.steps)
    host = Host(str(args.attempt), str(args.bin_dir), args.base_port)
    founding = host.founding_plan()
    plan = founding["plan"]
    # Later governance steps may follow these steps. Never let a prefix of
    # the founding itself pass as the complete set, even if it is active.
    def leaves(obj: dict, prefix: str = ""):
        for key, value in obj.items():
            if isinstance(value, dict):
                yield from leaves(value, prefix + key + ".")
            else:
                yield prefix + key, value
    expected = {"baseline": document["foundation"], "schema": plan["schema"]}
    for row, name in zip(document["steps"], PLAN_FIELDS):
        _need(row["name"] == name, "the order of the steps differs from genesis")
        values = row["effective_height"], row["qualification"], row["successor"]
        expected.update(zip(PLAN_FIELDS[name], values, strict=True))
    _need(document["network_id"] == founding["network_id"] and len(document["steps"]) <= len(PLAN_FIELDS)
          and sorted(leaves(plan)) == sorted(expected.items()), "the steps do not cover the founding plan")
    seats = host.each(host.seat)
    states = compare(document["steps"], document["network_id"], seats, more=True)
    complete = all(row["state"] == "Activated" for row in states)
    print(json.dumps({"network_id": document["network_id"], "height": min(seat["height"] for seat in seats),
                      "complete": complete,
                      "steps": [{name: row[name] for name in ("name", "state", "height")} for row in states]}))
    return 0 if complete else NOT_YET


def check_source(text: str) -> bool:
    """Whether a program from this source refuses to sign for a step while the move of data before it is unfinished."""
    def body(name: str) -> str:
        found = re.search(rf"^(?:pub )?fn {name}\(.*?^}}$", text, re.M | re.S)
        return found.group() if found else ""
    return (all(text.count(line) == 1 for line in CHECK_TEXTS)
            and set(re.findall(r'=> \("([A-Za-z]+)", ', body("migration_not_ready"))) == CHECK_STATES
            and "blocking_migration(" in body("check_migration_support")
            and len(re.findall(r"^    check_migration_support\(.*\)\?;$", body("sign_support"), re.M)) == 1)


def _source(commit: str) -> str:
    """The source of the check at the commit that the validators report."""
    _need(re.fullmatch("[0-9a-f]{40}", commit), "the validators do not name the commit of their program")
    child = subprocess.run(["git", "--no-replace-objects", "show", f"{commit}:{CHECK}"], text=True, capture_output=True,
                           cwd=Path(__file__).resolve().parents[1], timeout=60)
    _need(child.returncode == 0, f"this copy of the source does not know the program {commit}")
    return child.stdout


def _node(digest: bytes) -> bytes:
    """A hash as the ledger writes it: the last bit is always set."""
    return digest[:-1] + bytes([digest[-1] | 1])


def block_root(hashes: list[str]) -> str:
    """The root that the header of a block names for exactly these transactions."""
    def join(tag: bytes, *parts: bytes) -> bytes:
        return _node(hashlib.blake2b(tag + b"\0" + b"".join(parts), digest_size=32).digest())
    level = [join(b"iroha:merkle:leaf:v1", bytes.fromhex(value)) for value in hashes]
    while len(level) > 1:
        level = [join(b"iroha:merkle:internal:v1", *level[at:at + 2]) if at + 1 < len(level) else level[at]
                 for at in range(0, len(level), 2)]
    return level[0].hex()


def _hex(value) -> str:
    found = re.search(HEX, value) if isinstance(value, str) else None
    _need(found, "the network shows its blocks in a form that this release does not know")
    return found.group().lower()


def _foreign(row: dict, own: set[str]) -> bool:
    return row["block"] != 1 and "authority" in row and str(row["authority"]) not in own


def _keepalives(instructions: list[dict]) -> set[str]:
    """The transactions that hold one heartbeat of a validator and nothing else. Each of the four sends one a day, with a
    key that it makes itself. It only brings a block."""
    held = {}
    for row in instructions:
        held.setdefault(row["transaction_hash"], []).append(row["box"]["wire_id"])
    return {name for name, kinds in held.items() if kinds == [KEEPALIVE]}


def _by_block(transactions: list[dict], own: set[str], kept: set[str] = frozenset()) -> dict[int, list[dict]]:
    """A visible foreign transaction stops the run even while another reader is behind."""
    grouped = {}
    for row in transactions:
        height = row["block"]
        _need(type(height) is int and height > 0, "a transaction lies outside the inspected blocks")
        if _foreign(row, own) and row.get("hash") not in kept:
            raise ValueError(f"block {height} holds a transaction of another account: "
                             f"{row['authority']}. The steps are planned for a ledger without any. "
                             "Find out what it did before you go on")
        grouped.setdefault(height, []).append(row)
    return grouped


def _complete(blocks: list[dict], grouped: dict[int, list[dict]], tip: int) -> None:
    """Require every block through the same tip, with every transaction visible and attributed."""
    _need(tip > 0 and len(blocks) == tip and sorted(row["height"] for row in blocks) == list(range(1, tip + 1)),
          "the network does not show every block through the validators' tip")
    _need(all(height <= tip for height in grouped), "a transaction lies outside the inspected blocks")
    for block in blocks:
        if block["height"] == 1:
            continue
        rows = grouped.get(block["height"], [])
        _need(all("authority" in row for row in rows), "a transaction has no authority")
        hashes, root = [_hex(row["hash"]) for row in rows], block["transactions_hash"]
        # The rows say nothing about their order within the block.
        seen = _hex(root) in (block_root(hashes), block_root(hashes[::-1])) if hashes and root else not hashes and not root
        _need(seen and block["transactions_total"] == len(rows),
              f"block {block['height']} holds a transaction that is not shown")


def _check_release(seats: list[dict], steps: list[dict]) -> None:
    """Every validator supports every step that it can judge now. It can judge those behind `ENGINE` only when that one is
    active. Whether a migration is ready is a separate check at signing."""
    engine = next(({name: row[name] for name in FIELDS} for row in steps if row["name"] == ENGINE), None)

    def supported(info, selection):
        return (isinstance(info, dict) and info.get("selection_id_hex") == selection
                and info.get("supported") is True and info.get("missing_definition_hex") is None)

    for number, seat in enumerate(seats, 1):
        _need(supported(seat["current_support"], seat["selection"]),
              f"validator {number} does not confirm support for its current selection")
        waiting = [row for row in seat["steps"] if row["state"] == "Scheduled"]
        shown = seat["scheduled_support"]
        # The height behind which this validator cannot judge a step yet.
        blind = next((row["effective_height"] for row in waiting if {name: row[name] for name in FIELDS} == engine), None)
        # Both runtime endpoints order entries by effective height, then change-set ID.
        _need(isinstance(shown, list) and len(shown) == len(waiting),
              f"validator {number} does not report the same scheduled steps in its release and upgrade list")
        for row, entry in zip(waiting, shown, strict=True):
            _need(isinstance(entry, dict) and entry.get("id_hex") == row["id_hex"]
                  and entry.get("effective_height") == row["effective_height"]
                  and (entry.get("unresolved") is None and supported(entry.get("successor"), row["successor"])
                       or blind is not None and row["effective_height"] > blind
                       and entry.get("unresolved") == NO_ENGINE and entry.get("successor") is None),
                  f"validator {number} does not confirm support for step {row['id_hex']} at height {row['effective_height']}")


class Steps:
    """One run on the Mac. `host` asks the validators, and everything else goes out with the clock account."""

    def __init__(self, host, iroha: Path, client: Path, own: set[str], steps: list[dict], network: str,
                 foundation: str, output: Path):
        self.host, self.iroha, self.client, self.own = host, iroha, client, own
        self.steps, self.network, self.foundation, self.output = steps, network, foundation, output
        self.last, self.sent, self.seats = None, 0, []

    def look(self) -> list[dict]:
        self.seats = self.host({"do": "look"})
        states = compare(self.steps, self.network, self.seats)
        _need(len({(seat["commit"], seat["release"]) for seat in self.seats}) == 1, "the validators run different programs")
        for row in states:
            _need(not row["lost"],
                  f"step {row['name']} is {', '.join(sorted(set(row['lost'])))} and can never become active. "
                  "The later steps need it, so nothing may open to the outside")
        _check_release(self.seats, self.steps)
        return states

    def height(self) -> int:
        return min(seat["height"] for seat in self.seats)

    def ask(self, *words: str, text: str = "", timeout: float = 360) -> subprocess.CompletedProcess:
        return subprocess.run([str(self.iroha), "--machine", "--config", str(self.client), *words], input=text,
                              text=True, capture_output=True, timeout=timeout, env=PLAIN)

    def feed(self, name: str, timeout: float) -> list[dict]:
        child = self.ask("explorer", name, "--all", "--limit", str(PAGE_ROWS), "-o", "json", timeout=timeout)
        _need(child.returncode == 0, f"cannot read the {name} of the network: {_reason(child.stderr)}")
        try:
            page = json.loads(child.stdout)
            _need(page.get("next_cursor") is None, "another page is missing")
            return page["items"]
        except (ValueError, KeyError, TypeError, AttributeError):
            raise ValueError(f"the network shows its {name} in a form that this release does not know") from None

    def quiet(self) -> None:
        """Every block up to the last one holds only our transactions. A reader that is a moment behind gets a moment."""
        deadline, heights, feeds = time.monotonic() + BLOCK_SECONDS, [], []

        def remaining() -> float:
            left = deadline - time.monotonic()
            _need(left > 0, f"the validators do not show one and the same last block within {BLOCK_SECONDS} seconds: "
                            f"{heights}, and {len(feeds[0]) if feeds else 0} blocks can be read")
            return left

        while True:
            heights = self.host({"do": "heights"}, timeout=remaining())
            _need(len(heights) == SEATS, "not all validators have answered")
            feeds = [self.feed("blocks", remaining()), self.feed("transactions", remaining())]
            kept = set()
            if any(type(row.get("block")) is int and _foreign(row, self.own) for row in feeds[1]):
                try:
                    kept = _keepalives(self.feed("instructions", remaining()))
                except (KeyError, TypeError):
                    raise ValueError("the network shows its instructions in a form that this release does not know") from None
            grouped = _by_block(feeds[1], self.own, kept)
            if (len(set(heights)) == 1 and len(feeds[0]) == heights[0]
                    and self.host({"do": "heights"}, timeout=remaining()) == heights):
                _complete(feeds[0], grouped, heights[0])
                remaining()
                return
            time.sleep(min(2, remaining()))

    def block(self) -> None:
        """Send one small transaction, so that a block comes, and wait for it at all four validators."""
        before = max(self.host({"do": "heights"}))
        if self.last is not None:
            time.sleep(max(0, self.last + PAUSE - time.monotonic()))
        self.last = time.monotonic()
        try:
            child = self.ask("--fee-payer", "authority", "tx", "ping", "--msg", "block")
            said = _reason(child.stderr) if child.returncode else "it was accepted"
        except subprocess.TimeoutExpired:
            said = "the program did not answer in time"
        self.sent += 1
        while min(self.host({"do": "heights"})) <= before:
            # The answer can get lost when the block was made, so only the heights decide.
            _need(time.monotonic() < self.last + BLOCK_SECONDS,
                  f"no new block at all four validators within {BLOCK_SECONDS} seconds after block {before}. "
                  f"The last small transaction: {said}")
            time.sleep(2)

    def confirmed(self, row: dict) -> bool:
        committee, step = self.seats[0]["committee"], [row["id_hex"], row["predecessor"], row["successor"]]
        signers = sorted(validator for validator, *rest in row["confirmed"] if rest == step)
        return signers == sorted(committee) and len(set(committee)) == SEATS

    def room(self, place: int, states: list[dict]) -> None:
        """Say how many blocks are left for the step, and warn if the steps that are still open could need them all."""
        height, row = self.height(), states[place]
        left = row["end"] - height - 1
        _need(left > 1, f"step {row['name']} had to be active before height {row['end']}, and the chain is at {height}")
        still = self.steps[place:]
        moves = sum(step["name"] in MOVES for step in still)
        need = max(0, still[-1]["effective_height"] - height) + 3 * len(still) + WAIT_BLOCKS * moves
        print(f"Step {row['name']}: the chain is at {height}. The last possible height is {row['end'] - 1:,}, so "
              f"{left:,} blocks are left. The open steps need at most about {need}.", flush=True)
        if left < 2 * need:
            print("WARNING: that is not much. Do not stop this command now.", flush=True)

    def lead(self, place: int, upto: int, ready) -> list[dict]:
        """Small transactions up to a height, then the time of the notice, until `ready` says that it is enough."""
        said, first, began = False, None, None
        while True:
            states = self.look()
            row = states[place]
            if row["state"] == "Activated" or ready(row):
                return states
            wait = row["due_ms"] / 1000 - time.time()
            if self.height() < upto:
                self.block()
            elif wait > 0:
                if not said:
                    print(f"Step {row['name']} can become active in {wait / 60:.0f} minutes at the earliest. Waiting.",
                          flush=True)
                    said = True
                time.sleep(min(wait, 60))
            else:
                if first is None:
                    first, began = self.height(), time.monotonic()
                _need(self.height() - first < WAIT_BLOCKS and time.monotonic() - began < WAIT_SECONDS,
                      f"step {row['name']} is still not active at all four validators after "
                      f"{self.height() - first} more blocks")
                self.block()

    def refusal(self, row: dict, text: str) -> str:
        """Why a validator did not sign: a state worth waiting for, by its name. Everything else stops the command."""
        name = row["name"]
        code, message = _attestation_error(text)
        _need(WRONG_ORDER not in text, f"a validator does not sign for step {name}: {_reason(text)}")
        _need(len(NOT_READY.findall(message)) <= 1,
              f"a validator names several moves of data before step {name}: {_reason(text)}")
        if code == "query_validation_failed" and (found := NOT_READY.fullmatch(message)):
            move, state, height = found.groups()
            _need(move in row["definitions"], f"the move of data {move} does not belong to step {name}")
            _need(MOVES.get(name) == state and (height == "-") == (state in ("Absent", "Running")),
                  f"the move of data before step {name} is {state} (height {height}). It does not become ready by waiting")
            return state
        _need(code == ASK_AGAIN and "migration_not_ready" not in text,
              f"a validator does not sign for step {name}: {_reason(text)}")
        return "not checked yet"

    def confirm(self, place: int) -> None:
        """All four signatures first. Only then the four confirmations go out, in one transaction."""
        states = self.look()
        row = states[place]
        self.ready(place, states)
        self.quiet()
        signed, seen, first, began = [], None, self.height(), time.monotonic()
        while len(signed) < SEATS:
            answer = self.host({"do": "sign", "seat": len(signed), "id": row["id_hex"]})
            if "signed" in answer:
                one = answer["signed"]
                _need(isinstance(one, list) and len(one) == 1 and one[0] and one[0] not in signed,
                      f"validator {len(signed) + 1} has not signed exactly one confirmation of its own")
                signed += one
                continue
            state = self.refusal(row, answer["refused"])
            if state != seen:
                print(f"Step {row['name']}: validator {len(signed) + 1} does not sign yet, the move of data before it "
                      f"is: {state}.", flush=True)
                seen = state
            blocks = min(self.host({"do": "heights"})) - first
            _need(blocks < WAIT_BLOCKS and time.monotonic() - began < WAIT_SECONDS,
                  f"validator {len(signed) + 1} does not sign for step {row['name']} after {blocks} more blocks. "
                  f"The last state: {seen}")
            self.block() if state in CHECK_STATES else time.sleep(PAUSE)
        self.quiet()
        # The last look before the confirmations go out.
        self.ready(place, self.look())
        child = self.ask("--fee-payer", "authority", "tx", "stdin", text=json.dumps(signed))
        said = _reason(child.stderr) if child.returncode else "it was accepted"
        began = time.monotonic()
        while True:
            row = self.look()[place]
            if row["state"] == "Activated" or self.confirmed(row):
                return
            _need(time.monotonic() - began < BLOCK_SECONDS,
                  f"the four confirmations of step {row['name']} are not on the ledger. Their transaction: {said}. "
                  "Run this again")
            time.sleep(2)

    def ready(self, place: int, states: list[dict]) -> None:
        """The step before is active, its result is what the chain runs with now, and this step waits."""
        row = states[place]
        _need([one["state"] for one in states] == ["Activated"] * place + ["Scheduled"] * (len(states) - place),
              f"step {row['name']} is not the next one. Nothing was sent for it")
        _need({seat["selection"] for seat in self.seats} == {row["predecessor"]},
              f"the chain does not run with the result of the step before {row['name']}. Nothing was sent for it")

    def write(self, states: list[dict]) -> None:
        text = json.dumps(record(self.steps, self.network, self.foundation, states), indent=2) + "\n"
        new = self.output.with_name(self.output.name + ".new")
        new.write_text(text, "utf-8")
        os.replace(new, self.output)

    def drive(self) -> list[dict]:
        states = self.look()
        for place, step in enumerate(self.steps):
            if states[place]["state"] != "Activated":
                self.room(place, states)
                self.quiet()
                # The confirmations are in the block after `height - 2`, and the block after that one can bring the step.
                states = self.lead(place, step["effective_height"] - 2, lambda row: self.confirmed(row) or (
                    self.height() >= row["effective_height"] - 2 and time.time() * 1000 >= row["due_ms"]))
                if states[place]["state"] != "Activated" and not self.confirmed(states[place]):
                    self.confirm(place)
                states = self.lead(place, step["effective_height"] - 1, lambda row: False)
                print(f"Step {step['name']} is active since block {states[place]['height']}.", flush=True)
            self.write(states)
        _need({seat["selection"] for seat in self.seats} == {self.steps[-1]["successor"]},
              "every step is active, but the chain does not run with the result of the last one")
        return states


def _ask_host(argv: list[str], place: dict):
    """Run `serve` of this very file where the validators are. Its text goes over the standard input."""
    source = Path(__file__).read_text("utf-8")

    def ask(request: dict, *, timeout: float = 300):
        code = ("import json, types\nm = types.ModuleType('taira_race_steps')\n"
                f"exec(compile({source!r}, 'taira_race_steps.py', 'exec'), m.__dict__)\n"
                f"print(m.serve({place!r}, {request!r}))\n")
        child = subprocess.run(argv, input=code, text=True, capture_output=True, timeout=timeout)
        try:
            found = json.loads(child.stdout)
        except ValueError:
            raise ValueError(f"no answer from the machine of the validators: {_reason(child.stderr)}") from None
        _need("answer" in found, str(found.get("error")))
        return found["answer"]
    return ask


def _account(iroha: Path, key: str, prefix: int) -> str:
    child = subprocess.run([str(iroha), "--machine", "tools", "address", "convert", key, "--network-prefix",
                            str(prefix), "--format", "json"], text=True, capture_output=True, timeout=60, input="", env=PLAIN)
    try:
        return json.loads(child.stdout)["i105"]["value"]
    except (ValueError, KeyError, TypeError):
        raise ValueError(f"the program does not accept the public key {key}") from None


def run(args: argparse.Namespace) -> int:
    from taira_constants import CHAIN_DISCRIMINANT
    import taira_deploy_genesis as founding
    from taira_price import _client

    argv, port = [sys.executable, "-I", "-"], args.base_port
    if args.state_dir:
        import deploy_taira
        profile = json.loads((args.state_dir / "operator.json").read_text("utf-8"))
        argv, port = deploy_taira.routes(profile)["guest_ssh"]["argv"], profile["base_port"]
        _need(args.base_port in (None, port), "the validators on the server have other ports")
    _need(port, "--base-port is missing")
    host = _ask_host(argv, {"attempt": str(args.attempt), "bin_dir": str(args.bin_dir), "base_port": port})
    facts = host({"do": "facts"})
    network, _ = _client(args.clock_client)
    _need(network == facts["network_id"], "the client file of the clock account belongs to another network")
    key = tomllib.loads(args.clock_client.read_text("utf-8")).get("account", {}).get("public_key")
    _need(founding.CLOCK_KEY and key == founding.CLOCK_KEY,
          "the client file is not that of the clock account of this release")
    steps = [{**{name: row[name] for name in ("name", *FIELDS[:3])}, "effective_height": row["height"]}
             for row in founding.planned_steps(facts["plan"])]
    own = {founding.clock_account(args.iroha), _account(args.iroha, facts["canary"], CHAIN_DISCRIMINANT),
           *facts["accounts"]}
    if args.output.exists():
        before = read_record(args.output)
        _need(before["network_id"] == network and [{**row, "id_hex": None} for row in before["steps"]]
              == [{**row, "id_hex": None} for row in steps], f"{args.output} belongs to another founding. Move it away first")
    work = Steps(host, args.iroha, args.clock_client, own, steps, network, steps[0]["predecessor"], args.output)
    states = work.look()
    commit = work.seats[0]["commit"]
    _need(check_source(_source(commit)),
          f"the program {commit} signs for a step without looking at the move of data before it. "
          "The steps cannot be brought into force with it")
    print(f"Network {network}, program {commit}, block {work.height()}.")
    for row in states:
        since = f" since block {row['height']}" if row["height"] else ""
        print(f"  {row['name']:<14}{row['effective_height']:>6}  {row['state']}{since}")
    todo = [row for row in states if row["state"] != "Activated"]
    if not todo:
        states = work.drive()
        print(f"Every step is active at all four validators. The public file is {args.output}.")
        return 0
    if not args.send:
        work.quiet()
        print(f"""
This will happen, one step after the other, for {', '.join(row['name'] for row in todo)}:
- At the height of the step all four validators sign a confirmation, and the clock account sends the four together.
- Small transactions of the clock account carry the chain to block {todo[-1]['effective_height'] + 1}, about one for each block.
  Each of them only writes one word into the log of the validators.
- The next step begins only when the one before is active at all four validators.
Nothing opens to the outside, and the opening of Parliament is a command of its own.

NOTHING WAS SENT. The same command with these words at the end does it:
  --send --network {shlex.quote(network)}""")
        return 0
    _need(args.network == network, f"--send needs --network {network}, the network of these validators")
    work.drive()
    print(f"Every step is active at all four validators. {work.sent} small transactions were sent. "
          f"The public file is {args.output}.")
    return 0


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    for name, help_text in (("status", "read where the steps stand, on the machine of the validators"),
                            ("run", "bring the open steps into force, from the Mac")):
        command = commands.add_parser(name, help=help_text)
        folder = {"type": Path, "required": True}
        command.add_argument("--attempt", help="folder of the founding, where the validators run", **folder)
        command.add_argument("--bin-dir", help="folder with the iroha program of the release there", **folder)
        command.add_argument("--base-port", help="port of the first validator on 127.0.0.1", type=int,
                             required=name == "status")
        if name == "status":
            command.add_argument("--steps", help="the public file that `run` has written", **folder)
            continue
        command.add_argument("--state-dir", type=Path,
                             help="state folder of deploy_taira.py, if the validators run on the server")
        command.add_argument("--iroha", help="the iroha program of the release on this machine", **folder)
        command.add_argument("--clock-client", help="client file of the clock account, with a tunnel as torii_url", **folder)
        command.add_argument("--output", help="the public file of the steps, written after each of them", **folder)
        command.add_argument("--send", action="store_true", help="do it. It needs --network")
        command.add_argument("--network", help="the network that this is for, so that it reaches no other one")
    args = parser.parse_args(argv)
    try:
        return {"status": status, "run": run}[args.command](args)
    except (ValueError, OSError, KeyError, TypeError, subprocess.SubprocessError) as error:
        text = error
        if isinstance(error, subprocess.TimeoutExpired):
            text = "a program did not answer in time"
        elif isinstance(error, (KeyError, TypeError)):
            text = f"something has another form than this release knows: {error!r}"
        print(f"STOPPED: {text}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
