#!/usr/bin/env python3
"""Measure SoraNet's transport and relay admission and judge them.

The scenarios live in the ignored tests `strict_transport_matrix` and
`relay_matrix` of `soranet-relay`. This script runs them, applies the acceptance
criteria from `specs/soranet/transport_qualification.md` and writes one JSON
report.

`--tier quick` finishes in about a minute and only finds defects. Only
`--tier full` on a quiet host produces evidence for a gate, and only with a
program that this script built itself from an unmodified commit. The script
never opens a gate itself.

Exit status: 0 when every criterion passes, 1 when one fails, 2 when the run
cannot be judged.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import datetime
import hashlib
import json
import os
import platform
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Iterable

REPO_ROOT = Path(__file__).resolve().parents[1]
TESTS = "runtime::qualification::"
TICK_US = 5_000

# Scenarios whose result depends on packet timing. They run alone.
TIMING = ("host-timer", "payload-visibility", "clear", "cpu-pressure")
# Scenarios that only check delivery, survival or cleanup. They may overlap.
DELIVERY = (
    "wan",
    "loss-1",
    "loss-5",
    "burst-loss",
    "acknowledgement-loss",
    "reorder-duplicate",
    "jitter-30ms",
    "rtt-300ms",
    "mtu-1280",
    "narrow-link",
    "overloaded-link",
    "concurrent",
    "churn",
)
# The complete relay. Each scenario loads the processor with puzzles, so they
# run one at a time, after everything that measures packet timing.
RELAY = ("relay-flood", "relay-crowd", "relay-churn", "relay-shutdown")
# Reasons with which a strict circuit ends itself. The end of a session causes none of them.
LIMITS = {
    "connection_lost",
    "path_overloaded",
    "peer_silent",
    "peer_too_fast",
    "protocol",
    "repair_deadline",
    "send_stalled",
}
# A receiver judges loss over 2,048 ticks, so an overloaded circuit may need
# two such windows to end, and a circuit near the limit must outlast as many.
# The flood needs time for the relay's penalties.
MINIMUM_SECONDS = {"acknowledgement-loss": 25, "overloaded-link": 25, "relay-flood": 40}
# Two such windows, and one second for the end itself.
OVERLOAD_SECONDS = 2 * 2_048 * TICK_US / 1_000_000 + 1
# Two idle circuits that differ more than this say that the host, not the payload, shapes the
# packets. Then a difference between idle and busy circuits proves nothing either way.
CONTROL_DISTANCE = 0.05
# What the criteria demand and no scenario measures. Evidence for a gate needs it from elsewhere.
NOT_MEASURED = {
    "T6": "a shipping client",
    "T7": "a real network between two hosts",
    "Q2": "slow readers and partial writes",
    "Q3": "cancellation, reset and disconnection at any point, and receipts and settlements",
    "Q4": "a paid VPN session",
    "Q5": "a VPN session on Linux with a real TUN device, routes and DNS",
    "Q6": "a real network between separate hosts",
}


@dataclass(frozen=True)
class Tier:
    timing_seconds: int
    delivery_seconds: int
    parallel: int
    minimum_samples: int


TIERS = {
    "quick": Tier(timing_seconds=8, delivery_seconds=12, parallel=7, minimum_samples=1_000),
    "full": Tier(
        timing_seconds=1_800, delivery_seconds=600, parallel=1, minimum_samples=100_000
    ),
}


@dataclass(frozen=True)
class Check:
    """One criterion. `passed` is None when the host cannot decide it."""

    criterion: str
    scenario: str
    passed: bool | None
    detail: str


def directions(report: dict[str, Any]) -> Iterable[tuple[str, dict[str, Any]]]:
    return ((name, report[name]) for name in ("to_relay", "to_client"))


def host_is_quiet(timer: dict[str, Any], load: float, cpus: int) -> tuple[bool, str]:
    """Whether the bare 5 ms timer of this host is good enough to judge timing."""
    p99 = timer["interval"]["p99_us"]
    quiet = load <= cpus / 2 and p99 <= TICK_US + 1_000 and timer["missed_slots"] == 0
    return quiet, (
        f"load {load:.1f} on {cpus} CPUs, bare timer p99 {p99} us, "
        f"{timer['missed_slots']} missed slots"
    )


def judge_schedule(report: dict[str, Any], quiet: bool) -> list[Check]:
    """T1: one cell for each tick."""
    checks = []
    expected = report["observed_seconds"] * 1_000_000 / TICK_US
    for name, side in directions(report):
        share = side["observed"]["cells"] / max(expected, 1)
        p99 = side["observed"]["interval"]["p99_us"]
        passed = 0.999 <= share <= 1.001 and p99 <= TICK_US + 1_000
        checks.append(
            Check(
                "T1 schedule",
                report["scenario"],
                passed if quiet else None,
                f"{name}: {share:.2%} of the slots, interval p99 {p99} us",
            )
        )
    return checks


def judge_visibility(report: dict[str, Any], quiet: bool, samples: int) -> list[Check]:
    """T2: payload changes neither packet times nor packet sizes."""
    checks = []
    for name in ("to_relay", "to_client"):
        loaded = report["idle_against_saturated"][name]
        idle = report["idle_against_idle"][name]
        enough = report["survived"] and min(loaded["samples"], idle["samples"]) >= samples
        distances = {
            measure: (loaded[measure], idle[measure])
            for measure in ("interval_distance", "size_distance")
        }
        # An observer also counts the small packets that carry only acknowledgements.
        distances["acknowledgements_per_cell"] = tuple(
            abs(left - right)
            for left, right in (
                side["acknowledgements_per_cell"] for side in (loaded, idle)
            )
        )
        for measure, (with_payload, control) in distances.items():
            passed = with_payload <= control + 0.02
            decided = quiet and enough and control <= CONTROL_DISTANCE
            checks.append(
                Check(
                    "T2 payload independence",
                    report["scenario"],
                    passed if decided else None,
                    f"{name}: {measure} differs by {with_payload:.4f} with payload, "
                    f"by {control:.4f} between idle circuits",
                )
            )
    return checks


def judge_delivery(report: dict[str, Any]) -> Check:
    """T3: the circuit survives and delivers. The harness checks the order."""
    limits = {reason for _, side in directions(report) for reason in side["closures"]} & LIMITS
    passed = report["survived"] and not limits and report["echoed_messages"] > 0
    detail = (
        f"{report['echoed_messages']} messages echoed in "
        f"{report['observed_seconds']:.1f} s, close reason "
        f"{report['client_close_reason'] or 'none'}"
    )
    if not passed:
        # The side that ended the circuit counted why, also when it ended before the observation.
        ended = [f"{name}: {side['closures']}" for name, side in directions(report)]
        detail += f", closures {', '.join(ended)}"
    return Check("T3 delivery under faults", report["scenario"], passed, detail)


def judge_overload(report: dict[str, Any]) -> Check:
    """T4: a path that cannot carry the rate ends the circuit."""
    reasons = [side["closures"] for _, side in directions(report)]
    passed = (
        not report["survived"]
        and any("path_overloaded" in r for r in reasons)
        and report["observed_seconds"] <= OVERLOAD_SECONDS
    )
    return Check(
        "T4 overload fails closed",
        report["scenario"],
        passed,
        f"ended after {report['observed_seconds']:.1f} s with {reasons}",
    )


def judge_concurrent(report: dict[str, Any]) -> list[Check]:
    """T3 for every circuit of a full relay."""
    return [judge_delivery(circuit) for circuit in report["circuits"]]


def judge_churn(report: dict[str, Any]) -> Check:
    """T5: abandoned circuits leave neither tasks nor memory behind."""
    tasks, memory = report["tasks"], report["resident_kib"]
    growth = memory["end"] - memory["before"]
    allowed = 8 * 1_024 + 4 * report["circuits"]
    # A process always has memory. Zero means that nobody measured it.
    measured = min(memory["before"], memory["end"]) > 0
    return Check(
        "T5 resource release",
        report["scenario"],
        report["tasks_released"] and report["circuits"] > 0 and measured and growth <= allowed,
        f"{report['circuits']} circuits, tasks {tasks['before']} to {tasks['end']}, "
        f"resident {growth:+} KiB of {allowed} allowed",
    )


def judge_flood(report: dict[str, Any], quiet: bool) -> list[Check]:
    """Q1: honest clients get in while others attack the admission."""
    checks = []
    for phase in ("quiet", "flooded"):
        clients = report[phase]
        share = clients["admitted"] / max(clients["attempts"], 1)
        # Every client solves its puzzle on this host, so a busy host decides
        # nothing here either.
        passed = clients["attempts"] > 0 and share >= 0.99
        checks.append(
            Check(
                "Q1 admission",
                f"{report['scenario']} {phase}",
                passed if quiet or passed else None,
                f"{clients['admitted']} of {clients['attempts']} honest clients, "
                f"p99 {clients['latency']['p99_us'] / 1_000:.0f} ms, "
                f"refused {clients['refused'] or 'none'}",
            )
        )
    attack = report["attack"]
    checks.append(
        Check(
            "Q1 admission",
            f"{report['scenario']} attack",
            attack["attempts"] > 0
            and attack["answered"] == 0
            and report["established_circuit_survived"],
            f"{attack['answered']} of {attack['attempts']} attacks answered, "
            f"earlier circuit survived: {report['established_circuit_survived']}",
        )
    )
    return checks


def judge_crowd(report: dict[str, Any]) -> list[Check]:
    """Q1: one network gets one share, and other networks do not notice."""
    checks = []
    for crowd in report["crowds"]:
        inside, others = crowd["crowd"], crowd["others"]
        checks.append(
            Check(
                "Q1 admission",
                f"{report['scenario']} {crowd['size']} {'IPv6' if crowd['ipv6'] else 'IPv4'}",
                0 < inside["admitted"] <= report["network_share"]
                and others["admitted"] == others["attempts"] > 0,
                f"{inside['admitted']} of {inside['attempts']} admitted from one network, "
                f"{others['admitted']} of {others['attempts']} from other networks",
            )
        )
    return checks


def judge_relay_churn(report: dict[str, Any]) -> list[Check]:
    """Q2: abandoned circuits leave no task, no memory and no used share."""
    released = judge_churn(report)
    return [
        Check("Q2 bounded resources", released.scenario, released.passed, released.detail),
        Check(
            "Q2 bounded resources",
            f"{report['scenario']} share",
            report["share_after"] == report["network_share"],
            f"{report['share_after']} of {report['network_share']} circuits afterwards",
        ),
    ]


def judge_shutdown(report: dict[str, Any]) -> Check:
    """Q3: a stopped relay tells every client and releases its files."""
    return Check(
        "Q3 failure",
        report["scenario"],
        report["told"] == report["circuits"] > 0 and report["serves_again"],
        f"{report['told']} of {report['circuits']} clients told, stopped after "
        f"{report['stopped_ms']} ms, serves again: {report['serves_again']}",
    )


def judge(
    reports: dict[str, dict[str, Any]], quiet: bool, samples: int
) -> list[Check]:
    """Apply every criterion. A scenario without a report fails."""
    judges: dict[str, Callable[[dict[str, Any]], list[Check]]] = {
        "payload-visibility": lambda r: judge_visibility(r, quiet, samples),
        "clear": lambda r: [*judge_schedule(r, quiet), judge_delivery(r)],
        "overloaded-link": lambda r: [judge_overload(r)],
        "concurrent": judge_concurrent,
        "churn": lambda r: [judge_churn(r)],
        "relay-flood": lambda r: judge_flood(r, quiet),
        "relay-crowd": judge_crowd,
        "relay-churn": judge_relay_churn,
        "relay-shutdown": lambda r: [judge_shutdown(r)],
    }
    checks = []
    for name in (*TIMING, *DELIVERY, *RELAY):
        if name not in reports:
            checks.append(Check("complete run", name, False, "no report"))
            continue
        if name == "host-timer":
            # `host_is_quiet` judges the host. It says nothing about SoraNet.
            continue
        judged = judges.get(name, lambda r: [judge_delivery(r)])(reports[name])
        checks += judged or [Check("complete run", name, False, "an empty report")]
    return checks


def exit_status(checks: list[Check]) -> int:
    if any(check.passed is False for check in checks):
        return 1
    return 2 if any(check.passed is None for check in checks) else 0


def test_name(scenario: str) -> str:
    return TESTS + ("relay_matrix" if scenario in RELAY else "strict_transport_matrix")


def run_scenario(
    binary: Path, name: str, seconds: int, seed: int, directory: Path
) -> dict[str, Any] | None:
    """Run one scenario in its own process and return its report."""
    seconds = max(seconds, MINIMUM_SECONDS.get(name, 0))
    output = directory / f"{name}.json"
    environment = {
        **os.environ,
        "SORANET_QUALIFY_SCENARIO": name,
        "SORANET_QUALIFY_SECONDS": str(seconds),
        "SORANET_QUALIFY_SEED": str(seed),
        "SORANET_QUALIFY_OUTPUT": str(output),
    }
    log = directory / f"{name}.log"
    try:
        with log.open("wb") as stream:
            code = subprocess.run(
                [binary, test_name(name), "--exact", "--ignored", "--nocapture"],
                cwd=REPO_ROOT / "tools/soranet-relay",
                env=environment,
                stdout=stream,
                stderr=subprocess.STDOUT,
                timeout=4 * seconds + 120,
                check=False,
            ).returncode
    except subprocess.TimeoutExpired:
        code = None
    if code != 0 or not output.exists():
        tail = log.read_text(errors="replace")[-2_000:]
        print(f"{name}: exit status {code}\n{tail}", file=sys.stderr)
        return None
    return json.loads(output.read_text().splitlines()[-1])


def revision() -> dict[str, Any]:
    def git(*arguments: str) -> str:
        return subprocess.run(
            ["git", *arguments], cwd=REPO_ROOT, check=True, capture_output=True, text=True
        ).stdout.strip()

    return {"commit": git("rev-parse", "HEAD"), "modified": bool(git("status", "--porcelain"))}


def test_program(messages: str) -> Path:
    """The test program among the messages of `cargo test --message-format json`."""
    for line in messages.splitlines():
        message = json.loads(line) if line.startswith("{") else {}
        if message.get("executable") and message.get("profile", {}).get("test"):
            return Path(message["executable"])
    raise RuntimeError("cargo built no test program")


def build() -> Path:
    """Compile the relay's library tests with the profile of a release."""
    command = "cargo test --release --locked --no-run --message-format json -p soranet-relay --lib"
    messages = subprocess.run(
        command.split(), cwd=REPO_ROOT, check=True, stdout=subprocess.PIPE, text=True
    ).stdout
    return test_program(messages)


def evidence_problems(
    tier: str,
    status: int,
    built_here: bool,
    revisions: tuple[dict[str, Any], dict[str, Any]],
    timer: dict[str, Any] | None,
) -> list[str]:
    """Why a run is no evidence for a gate."""
    before, after = revisions
    buffer = (timer or {}).get("receive_buffer_bytes", {"granted": 0, "wanted": 1})
    problems = {
        "only a full run is evidence": tier != "full",
        "not every criterion passed": status != 0,
        "the program was given, so its commit and profile are unknown": not built_here,
        "the checkout is modified": before["modified"] or after["modified"],
        "the commit changed during the run": before["commit"] != after["commit"],
        "the system limits the receive buffer of the relay": buffer["granted"] < buffer["wanted"],
    }
    return [problem for problem, present in problems.items() if present]


def positive(text: str) -> int:
    value = int(text)
    if value <= 0:
        raise argparse.ArgumentTypeError("must be greater than zero")
    return value


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "binary",
        type=Path,
        nargs="?",
        help="compiled soranet-relay library test binary; built with cargo if it is left out",
    )
    parser.add_argument("--tier", choices=TIERS, default="quick")
    parser.add_argument("--seed", type=positive, default=1)
    parser.add_argument("--output", type=Path, required=True, help="JSON report to write")
    arguments = parser.parse_args()
    before = revision()
    built_here = arguments.binary is None
    if not built_here and not arguments.binary.is_file():
        parser.error(f"no such binary: {arguments.binary}")
    binary = build() if built_here else arguments.binary.resolve()
    tier = TIERS[arguments.tier]
    load = os.getloadavg()[0]
    cpus = os.cpu_count() or 1

    with tempfile.TemporaryDirectory(prefix="soranet-qualification-") as name:
        directory = Path(name)

        def run(scenario: str, seconds: int) -> dict[str, Any] | None:
            return run_scenario(binary, scenario, seconds, arguments.seed, directory)

        results = {scenario: run(scenario, tier.timing_seconds) for scenario in TIMING}
        with concurrent.futures.ThreadPoolExecutor(tier.parallel) as pool:
            pending = {
                scenario: pool.submit(run, scenario, tier.delivery_seconds)
                for scenario in DELIVERY
            }
            results |= {scenario: future.result() for scenario, future in pending.items()}
        results |= {scenario: run(scenario, tier.delivery_seconds) for scenario in RELAY}
    reports = {scenario: report for scenario, report in results.items() if report}

    timer = reports.get("host-timer")
    quiet, host = (False, "no timer control")
    if timer:
        quiet, host = host_is_quiet(timer, load, cpus)
    checks = judge(reports, quiet, tier.minimum_samples)
    status = exit_status(checks)
    problems = evidence_problems(
        arguments.tier, status, built_here, (before, revision()), timer
    )
    summary = {
        "schema": "soranet.transport_qualification.v1",
        "tier": arguments.tier,
        "gate_evidence": not problems,
        "evidence_problems": problems,
        "not_measured": NOT_MEASURED,
        "finished_at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
        "seed": arguments.seed,
        "source": before,
        "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
        "host": {
            "system": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "cpus": cpus,
            "quiet": quiet,
            "detail": host,
        },
        "checks": [vars(check) for check in checks],
        "reports": reports,
    }
    arguments.output.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")

    print(f"host: {host}: {'quiet' if quiet else 'too busy to judge timing'}")
    for check in checks:
        verdict = {True: "pass", False: "FAIL", None: "undecided"}[check.passed]
        print(f"{verdict:9} {check.criterion:26} {check.scenario:22} {check.detail}")
    print(f"evidence for a gate: {'; '.join(problems) or 'yes, for the criteria above'}")
    return status


if __name__ == "__main__":
    sys.exit(main())
