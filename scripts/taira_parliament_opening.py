#!/usr/bin/env python3
"""The one-time opening of Parliament on the new Taira network, after the steps of `taira_race_steps.py`.

`check` sends nothing. It asks all four validators whether the signed plan may be sent now and ends with SEND NOW or
DO NOT SEND. The plan is sent by hand with the operator account, and only with a yes that the owner gave to this opening.

`run` does everything after that. Without `--send` it reads the network and sends nothing. With it:

1. All four validators sign that their program can take the new rules. The clock account sends the four together.
2. It waits until the notice has passed.
3. It checks everything at all four validators and goes on only if every line says OK.
4. Small transactions of the clock account carry the chain to the block before the start, one for each block, and each
   only after all four validators have the block before.
5. It checks everything again, sends the one transaction for the start block, and none after it.
6. It ends with PARLIAMENT IS ON, or says what is not true.

A plan can start at exactly one block. Taira makes no empty blocks, so the chain stands still whenever this command
stops before that block, and the same command goes on from there. Its exit codes are 0 if all is well and 1 if not.
"""

from __future__ import annotations

import argparse
import json
import math
from pathlib import Path
import shlex
import subprocess
import sys
import time
import tomllib

import taira_race_steps as race
from taira_race_steps import SEATS, _need, _reason

MODULE = "iroha.governance.parliament.anonymous.v1"
CHANGE_FIELDS = {"network", "predecessor", "successor", "effective_height", "qualification"}
# The longest wait for a block after one small transaction, for a signature, and for a reader that is behind, in seconds.
BLOCK_SECONDS = 180
WAIT_SECONDS = 1800
# The clocks of this machine and of the validators may differ by this much.
CLOCK_SECONDS = 60
# From the block before the plan to its start: the signed plan, the four confirmations together, the start. Two more for blocks of others.
LEAST_BLOCKS, BLOCKS = 3, 5


class Host(race.Host):
    """What is asked where the validators run."""

    def opening(self, seat: int, change: dict) -> dict:
        """What one validator knows about this plan."""
        height, commit = self.height(seat)
        listing, release = self.tell(seat, "upgrade", "list"), self.tell(seat, "release")
        rows, others = [], []
        for item in listing["items"]:
            record = item["record"]
            if record["change_set"] != change:
                others += [item["id_hex"]] * (record["status"]["kind"] == "Scheduled")
                continue
            notice = record["notice"]
            rows.append({
                "id_hex": item["id_hex"], "state": record["status"]["kind"], "height": record["status"].get("content"),
                "window": record["support_window_blocks"],
                "due_ms": max(record["proposed_ms"] + notice["ms"],
                              record["approved_ms"] + notice["approval_cushion_ms"]),
                "confirmed": sorted(
                    row["attestation"]["validator"] for row in record["attestations"]
                    if [row["attestation"][name] for name in ("change_set", "predecessor", "successor")]
                    == [item["id_hex"], change["predecessor"], change["successor"]]),
                "can_run": [bool(entry.get("unresolved") is None and (entry.get("successor") or {}).get("supported") is True
                                 and entry["successor"].get("selection_id_hex") == change["successor"])
                            for entry in release["scheduled"] if entry["id_hex"] == item["id_hex"]],
            })
        return {"height": height, "commit": commit, "release": release["release_digest_hex"],
                "supported": release["selection"]["supported"] is True, "selection": listing["selection_id_hex"],
                "committee": sorted(listing["committee"]), "others": others, "plans": rows}

    def draft(self, seat: int, change: dict) -> bool:
        """Whether this validator drafts exactly this plan by itself."""
        return self.tell(seat, "upgrade", "draft", "--addition", MODULE, "--effective-height",
                         str(change["effective_height"]), "--qualification", change["qualification"]) == change

    def answer(self, request: dict):
        if request["do"] in ("opening", "draft"):
            ask = getattr(self, request["do"])
            return self.each(lambda seat: ask(seat, request["change"]))
        return super().answer(request)


def serve(place: dict, request: dict) -> str:
    """One question to the validators, as text, so that it can also be asked over a fixed SSH route."""
    try:
        return json.dumps({"answer": Host(**place).answer(request)})
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError) as error:
        return json.dumps({"error": str(error) if type(error) is ValueError else f"{type(error).__name__}: {error}"})


class Opening:
    """One run. `host` asks the validators, and everything that is sent goes out with the clock account."""

    def __init__(self, host, change: dict, roster: list[str], blocks: int, iroha: Path | None = None,
                 client: Path | None = None):
        self.host, self.change, self.roster, self.blocks = host, change, roster, blocks
        self.iroha, self.client, self.sent, self.seats = iroha, client, 0, []
        self.start = change["effective_height"]

    def look(self) -> None:
        self.seats = self.host({"do": "opening", "change": self.change})
        _need(len(self.seats) == SEATS, "not all validators have answered")

    def heights(self) -> list[int]:
        heights = self.host({"do": "heights"})
        _need(len(heights) == SEATS, "not all validators have answered")
        return heights

    def plan(self) -> dict:
        """The plan as the first validator shows it, if all four know it exactly once."""
        plans = [seat["plans"] for seat in self.seats]
        _need(all(len(rows) == 1 for rows in plans) and len({rows[0]["id_hex"] for rows in plans}) == 1,
              "the plan does not stand exactly once at all four validators. Send the signed plan first, "
              "or wait until all four have its block")
        return plans[0][0]

    def active(self) -> bool:
        return all([row["state"] for row in seat["plans"]] == ["Activated"] for seat in self.seats)

    def confirmed(self) -> bool:
        return all(seat["plans"][0]["confirmed"] == sorted(self.roster) for seat in self.seats)

    def common(self) -> list[tuple[bool, str]]:
        heights = [seat["height"] for seat in self.seats]
        return [
            (max(heights) - min(heights) <= 1, f"the four validators stand at the same block: {heights}"),
            (len({(seat["commit"], seat["release"]) for seat in self.seats}) == 1, "all four run the same program"),
            (all(seat["supported"] for seat in self.seats), "all four support the rules of now"),
            (all(seat["committee"] == sorted(self.roster) for seat in self.seats),
             "the four voting keys are those that signed the plan"),
            (not any(seat["others"] for seat in self.seats), "no other step is waiting"),
        ]

    def before(self) -> list[tuple[bool, str]]:
        self.look()
        now = max(seat["height"] for seat in self.seats)
        return [
            *self.common(),
            (all(seat["selection"] == self.change["predecessor"] for seat in self.seats),
             "the plan begins with the rules of now"),
            (not any(seat["plans"] for seat in self.seats), "this plan was never sent"),
            (all(self.host({"do": "draft", "change": self.change})), "each validator drafts exactly this plan by itself"),
            (self.start - now >= self.blocks, f"{self.start - now} blocks are left to the start at {self.start}. "
                                       f"At least {self.blocks} are needed"),
        ]

    def waiting(self) -> list[tuple[bool, str]]:
        """What must hold as long as the plan waits for its start block."""
        self.look()
        self.plan()
        plans, now = [seat["plans"][0] for seat in self.seats], max(seat["height"] for seat in self.seats)
        return [
            *self.common(),
            (all(seat["selection"] == self.change["predecessor"] for seat in self.seats),
             "the plan begins with the rules of now"),
            (all(row["state"] == "Scheduled" for row in plans), f"the plan waits: {[row['state'] for row in plans]}"),
            (all(row["window"] == 1 for row in plans), "the plan has exactly one start block"),
            (all(row["can_run"] == [True] for row in plans), "all four can run the new rules"),
            (now < self.start, f"the chain is at block {now}, and {self.start - now} are left to the start at {self.start}"),
        ]

    def ready(self) -> list[tuple[bool, str]]:
        rows = self.waiting()
        left = self.plan()["due_ms"] / 1000 + CLOCK_SECONDS - time.time()
        return [*rows, (self.confirmed(), "all four show the confirmations of all four"),
                (left <= 0, "the notice has passed" + (f". It needs {math.ceil(left / 60)} more minutes" if left > 0 else ""))]

    def after(self) -> list[tuple[bool, str]]:
        self.look()
        rows = [(row["state"], row["height"]) for seat in self.seats for row in seat["plans"]]
        return [
            (rows == [("Activated", self.start)] * SEATS, f"all four show the start at block {self.start}: {rows}"),
            (all(seat["selection"] == self.change["successor"] for seat in self.seats), "all four run with the new rules"),
            (all(seat["supported"] for seat in self.seats), "all four support them"),
        ]

    def ask(self, *words: str, text: str = "") -> subprocess.CompletedProcess:
        return subprocess.run([str(self.iroha), "--machine", "--config", str(self.client), "--fee-payer", "authority",
                               *words], input=text, text=True, capture_output=True, timeout=360, env=race.PLAIN)

    def confirm(self) -> None:
        """All four signatures first. Only then the four confirmations go out, in one transaction."""
        _need(say(self.waiting()), "the confirmations were not sent")
        _need(max(seat["height"] for seat in self.seats) < self.start - 1,
              "the confirmations would only come with the start block. This plan is over, and nothing was sent")
        change, signed, began = self.plan()["id_hex"], [], time.monotonic()
        while len(signed) < SEATS:
            answer = self.host({"do": "sign", "seat": len(signed), "id": change})
            if "signed" in answer:
                one = answer["signed"]
                _need(isinstance(one, list) and len(one) == 1 and one[0] and one[0] not in signed,
                      f"validator {len(signed) + 1} has not signed exactly one confirmation of its own")
                signed += one
                continue
            _need(race._attestation_error(answer["refused"])[0] == race.ASK_AGAIN,
                  f"validator {len(signed) + 1} does not sign: {_reason(answer['refused'])}")
            _need(time.monotonic() - began < WAIT_SECONDS,
                  f"validator {len(signed) + 1} does not sign after {WAIT_SECONDS // 60} minutes")
            time.sleep(5)
        child = self.ask("tx", "stdin", text=json.dumps(signed))
        said, began = _reason(child.stderr) if child.returncode else "it was accepted", time.monotonic()
        while True:
            self.look()
            self.plan()
            if self.confirmed():
                print("The confirmations of all four validators are on the ledger.", flush=True)
                return
            _need(time.monotonic() - began < BLOCK_SECONDS,
                  f"the confirmations are not on the ledger. Their transaction: {said}. Run this again")
            time.sleep(2)

    def level(self) -> int:
        """The height at which all four stand. A validator that is a moment behind gets a moment."""
        began = time.monotonic()
        while len(set(heights := self.heights())) != 1:
            _need(time.monotonic() - began < BLOCK_SECONDS, f"the four validators do not stand at the same block: {heights}")
            time.sleep(1)
        return heights[0]

    def block(self, before: int) -> int:
        """One small transaction, and the wait until all four validators have its block."""
        began = time.monotonic()
        try:
            child = self.ask("tx", "ping", "--msg", "block")
            said = _reason(child.stderr) if child.returncode else "it was accepted"
        except subprocess.TimeoutExpired:
            said = "the program did not answer in time"
        self.sent += 1
        while min(heights := self.heights()) <= before:
            # The answer can get lost when the block was made, so only the heights decide.
            _need(time.monotonic() - began < BLOCK_SECONDS,
                  f"no new block at all four validators within {BLOCK_SECONDS} seconds after block {before}. "
                  f"The last small transaction: {said}")
            time.sleep(1)
        _need(max(heights) == before + 1,
              f"the chain went from block {before} to {max(heights)} with one small transaction, so somebody else sends too. "
              "Find out who and what before you go on. The same command goes on from here")
        return before + 1

    def climb(self, target: int) -> None:
        """Up to this block and not one further."""
        height = self.level()
        while height < target:
            height = self.block(height)
            if height % 50 == 0 or height == target:
                print(f"Block {height}, {target - height} left to block {target}.", flush=True)

    def drive(self) -> None:
        self.look()
        self.plan()
        if not self.active():
            if not self.confirmed():
                self.confirm()
            left = self.plan()["due_ms"] / 1000 + CLOCK_SECONDS - time.time()
            if left > 0:
                print(f"The notice runs for {math.ceil(left / 60)} more minutes. Waiting.", flush=True)
            while (left := self.plan()["due_ms"] / 1000 + CLOCK_SECONDS - time.time()) > 0:
                time.sleep(min(left, 60))
            _need(say(self.ready()), "the chain was not moved. Nothing but what is missing may be sent now")
            print("READY. Now the chain runs to the block before the start.", flush=True)
            self.climb(self.start - 1)
            # The last moment at which the chain can still stand still.
            _need(say(self.ready()) and self.level() == self.start - 1,
                  f"the transaction for the start block {self.start} was not sent, and the chain stands still before it")
            print(f"READY at block {self.start - 1}. The next block is the start.", flush=True)
            self.climb(self.start)
            began = time.monotonic()
            while (self.look() or not self.active()) and time.monotonic() - began < 60:
                time.sleep(2)
        _need(say(self.after()), f"PARLIAMENT IS NOT ON. If the chain is past block {self.start}, this plan is over and has "
                                 "changed nothing, and the log of each validator names the reason at that block. "
                                 "Send nothing more before it is understood")
        print("PARLIAMENT IS ON", flush=True)


def say(rows: list[tuple[bool, str]]) -> bool:
    for good, text in rows:
        print(("OK              " if good else "STOP, NOT TRUE  ") + text, flush=True)
    return all(good for good, _ in rows)


def read_plan(path: Path) -> tuple[dict, list[str], int]:
    """The plan file with the two files it names: the drafted plan and the four voting keys in the order of signing."""
    plan = json.loads(path.read_text("utf-8"))
    change = json.loads((path.parent / plan["change_set"]).read_text("utf-8"))
    roster = json.loads((path.parent / plan["roster"]).read_text("utf-8"))
    _need(isinstance(change, dict) and CHANGE_FIELDS <= change.keys() and type(change["effective_height"]) is int,
          "the drafted plan has another form")
    _need(isinstance(roster, list) and len(roster) == SEATS == len(set(roster)), "the file must name four voting keys")
    blocks = plan.get("blocks", BLOCKS)
    _need(type(blocks) is int and blocks >= LEAST_BLOCKS, f"the plan file must leave at least {LEAST_BLOCKS} blocks")
    return change, roster, blocks


def _ask_host(argv: list[str], place: dict):
    """Run `serve` of this file, with the file of the steps, where the validators are. Both go over the standard input."""
    code = "import json, sys, types\n"
    for name, file in (("taira_race_steps", race.__file__), ("taira_parliament_opening", __file__)):
        code += (f"m = sys.modules[{name!r}] = types.ModuleType({name!r})\n"
                 f"exec(compile({Path(file).read_text('utf-8')!r}, {name + '.py'!r}, 'exec'), m.__dict__)\n")

    def ask(request: dict):
        child = subprocess.run(argv, input=code + f"print(m.serve({place!r}, {request!r}))\n", text=True,
                               capture_output=True, timeout=300)
        try:
            found = json.loads(child.stdout)
        except ValueError:
            raise ValueError(f"no answer from the machine of the validators: {_reason(child.stderr)}") from None
        _need("answer" in found, str(found.get("error")))
        return found["answer"]
    return ask


def start(args: argparse.Namespace) -> tuple[Opening, str]:
    argv, port = [sys.executable, "-I", "-"], args.base_port
    if args.state_dir:
        import deploy_taira
        profile = json.loads((args.state_dir / "operator.json").read_text("utf-8"))
        argv, port = deploy_taira.routes(profile)["guest_ssh"]["argv"], profile["base_port"]
        _need(args.base_port in (None, port), "the validators on the server have other ports")
    _need(port, "--base-port is missing")
    change, roster, blocks = read_plan(args.plan)
    host = _ask_host(argv, {"attempt": str(args.attempt), "bin_dir": str(args.bin_dir), "base_port": port})
    network = host({"do": "facts"})["network_id"]
    _need(change["network"] == network, "the plan belongs to another network than these validators")
    return Opening(host, change, roster, blocks, getattr(args, "iroha", None), getattr(args, "clock_client", None)), network


def check(args: argparse.Namespace) -> int:
    work, _ = start(args)
    if say(work.before()):
        print("\nSEND NOW, but only with the yes that the owner gave to this opening. Nobody can take it back, and after\n"
              "Parliament is on there is no way back either.")
        return 0
    print("\nDO NOT SEND")
    return 1


def run(args: argparse.Namespace) -> int:
    import taira_deploy_genesis as founding
    from taira_price import _client

    work, network = start(args)
    _need(_client(args.clock_client)[0] == network, "the client file of the clock account belongs to another network")
    key = tomllib.loads(args.clock_client.read_text("utf-8")).get("account", {}).get("public_key")
    _need(founding.CLOCK_KEY and key == founding.CLOCK_KEY,
          "the client file is not that of the clock account of this release")
    work.look()
    work.plan()
    if not args.send and not work.active():
        say(work.ready())
        left = work.start - max(seat["height"] for seat in work.seats)
        print(f"""
What is not yet OK above and comes by itself: the confirmations and the notice. This will happen:
- All four validators sign a confirmation, if one is missing, and the clock account sends the four together.
- After the notice small transactions of the clock account carry the chain to block {work.start}, about {left} of them,
  one for each block, in about {math.ceil(left * 5 / 60)} minutes. Each only writes one word into the log of the validators.
- At block {work.start} Parliament opens, once and for good. Between now and then nobody else may send anything.

NOTHING WAS SENT. The same command with these words at the end does it:
  --send --network {shlex.quote(network)}""")
        return 0
    _need(work.active() or args.network == network, f"--send needs --network {network}, the network of these validators")
    work.drive()
    print(f"{work.sent} small transactions were sent.")
    return 0


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    for name, help_text in (("check", "whether the signed plan may be sent now. Sends nothing"),
                            ("run", "everything after the plan was sent, up to the open Parliament")):
        command = commands.add_parser(name, help=help_text)
        folder = {"type": Path, "required": True}
        command.add_argument("--attempt", help="folder of the founding, where the validators run", **folder)
        command.add_argument("--bin-dir", help="folder with the iroha program of the release there", **folder)
        command.add_argument("--base-port", help="port of the first validator on 127.0.0.1", type=int)
        command.add_argument("--state-dir", type=Path,
                             help="state folder of deploy_taira.py, if the validators run on the server")
        command.add_argument("--plan", help="the plan file, next to the two files that it names", **folder)
        if name == "check":
            continue
        command.add_argument("--iroha", help="the iroha program of the release on this machine", **folder)
        command.add_argument("--clock-client", help="client file of the clock account, with a tunnel as torii_url", **folder)
        command.add_argument("--send", action="store_true", help="do it. It needs --network")
        command.add_argument("--network", help="the network that this is for, so that it reaches no other one")
    args = parser.parse_args(argv)
    try:
        return {"check": check, "run": run}[args.command](args)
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
