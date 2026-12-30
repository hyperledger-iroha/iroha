"""Regressions for the judgement of the SoraNet transport measurements."""

import copy
import importlib.util
import json
import stat
import sys
from pathlib import Path

import pytest

MODULE_PATH = Path(__file__).parents[1] / "soranet_transport_qualification.py"
SPEC = importlib.util.spec_from_file_location("soranet_transport_qualification", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
RUNNER = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = RUNNER
SPEC.loader.exec_module(RUNNER)


def side(cells: int = 2_000, p99: int = 5_400, closures: dict | None = None) -> dict:
    return {
        "observed": {"cells": cells, "interval": {"p99_us": p99}},
        "closures": closures or {},
    }


def circuit(name: str, **changes: object) -> dict:
    return {
        "scenario": name,
        "survived": True,
        "observed_seconds": 10.0,
        "echoed_messages": 900,
        "client_close_reason": "",
        "to_relay": side(),
        "to_client": side(),
        **changes,
    }


def difference(interval: float, size: float = 0.0, acknowledgements: float = 0.0) -> dict:
    one = {
        "samples": 100_000,
        "interval_distance": interval,
        "size_distance": size,
        "acknowledgements_per_cell": [0.1, 0.1 + acknowledgements],
    }
    return {"to_relay": one, "to_client": dict(one)}


def clients(attempts: int = 40, admitted: int | None = None) -> dict:
    admitted = attempts if admitted is None else admitted
    refused = {"handshake failed": attempts - admitted} if admitted < attempts else {}
    return {
        "attempts": attempts,
        "admitted": admitted,
        "refused": refused,
        "latency": {"p99_us": 900_000},
    }


def crowd(size: int = 48, admitted: int = 8, others: int = 8, ipv6: bool = False) -> dict:
    return {
        "size": size,
        "ipv6": ipv6,
        "crowd": clients(size, admitted),
        "others": clients(8, others),
    }


def relay_reports() -> dict:
    return {
        "relay-flood": {
            "scenario": "relay-flood",
            "quiet": clients(),
            "flooded": clients(),
            "attack": {"attempts": 500, "answered": 0},
            "established_circuit_survived": True,
        },
        "relay-crowd": {
            "scenario": "relay-crowd",
            "network_share": 8,
            "crowds": [crowd(), crowd(ipv6=True)],
        },
        "relay-churn": {
            "scenario": "relay-churn",
            "circuits": 400,
            "tasks_released": True,
            "tasks": {"before": 2, "end": 2},
            "resident_kib": {"before": 10, "end": 11},
            "share_after": 8,
            "network_share": 8,
        },
        "relay-shutdown": {
            "scenario": "relay-shutdown",
            "circuits": 16,
            "told": 16,
            "stopped_ms": 40,
            "serves_again": True,
        },
    }


def passing_reports() -> dict:
    reports = {name: circuit(name) for name in (*RUNNER.TIMING, *RUNNER.DELIVERY)}
    reports["host-timer"] = {
        "missed_slots": 0,
        "interval": {"p99_us": 5_200},
        "receive_buffer_bytes": {"granted": 8_388_608, "wanted": 8_388_608},
    }
    reports["payload-visibility"] = {
        "scenario": "payload-visibility",
        "survived": True,
        "idle_against_saturated": difference(0.03),
        "idle_against_idle": difference(0.02),
    }
    reports["overloaded-link"] = circuit(
        "overloaded-link", survived=False, to_relay=side(closures={"path_overloaded": 1})
    )
    reports["concurrent"] = {"circuits": [circuit("concurrent") for _ in range(8)]}
    reports["churn"] = {
        "scenario": "churn",
        "circuits": 40,
        "tasks_released": True,
        "tasks": {"before": 1, "end": 1},
        "resident_kib": {"before": 10, "end": 11},
    }
    return reports | relay_reports()


def failures(reports: dict, quiet: bool = True) -> set[str]:
    checks = RUNNER.judge(reports, quiet, 100_000)
    return {check.criterion for check in checks if check.passed is False}


def test_a_complete_run_on_a_quiet_host_passes() -> None:
    checks = RUNNER.judge(passing_reports(), True, 100_000)
    assert RUNNER.exit_status(checks) == 0


def test_a_busy_host_never_decides_timing() -> None:
    checks = RUNNER.judge(passing_reports(), False, 100_000)
    undecided = {check.criterion for check in checks if check.passed is None}
    assert undecided == {"T1 schedule", "T2 payload independence"}
    assert RUNNER.exit_status(checks) == 2


def test_too_few_samples_never_decide_payload_independence() -> None:
    checks = RUNNER.judge(passing_reports(), True, 100_001)
    assert RUNNER.exit_status(checks) == 2


def test_circuits_that_ended_never_decide_payload_independence() -> None:
    reports = passing_reports()
    reports["payload-visibility"]["survived"] = False
    assert RUNNER.exit_status(RUNNER.judge(reports, True, 100_000)) == 2


def test_idle_circuits_that_differ_never_decide_payload_independence() -> None:
    reports = passing_reports()
    reports["payload-visibility"]["idle_against_idle"] = difference(0.3)
    checks = RUNNER.judge(reports, True, 100_000)
    undecided = [check for check in checks if check.passed is None]
    assert len(undecided) == 2 and "interval_distance" in undecided[0].detail
    assert RUNNER.exit_status(checks) == 2


@pytest.mark.parametrize("name", [*RUNNER.TIMING, *RUNNER.DELIVERY, *RUNNER.RELAY])
def test_a_missing_scenario_fails(name: str) -> None:
    reports = passing_reports()
    del reports[name]
    assert "complete run" in failures(reports)


@pytest.mark.parametrize(
    ("name", "change", "criterion"),
    [
        ("clear", {"to_client": side(cells=1_990)}, "T1 schedule"),
        ("clear", {"to_client": side(p99=6_001)}, "T1 schedule"),
        ("loss-5", {"survived": False}, "T3 delivery under faults"),
        ("loss-5", {"to_relay": side(closures={"path_overloaded": 1})}, "T3 delivery under faults"),
        ("rtt-300ms", {"echoed_messages": 0}, "T3 delivery under faults"),
        ("overloaded-link", {"survived": True}, "T4 overload fails closed"),
        ("overloaded-link", {"to_relay": side(closures={"protocol": 1})}, "T4 overload fails closed"),
        ("overloaded-link", {"observed_seconds": 21.6}, "T4 overload fails closed"),
        ("churn", {"tasks_released": False}, "T5 resource release"),
        ("churn", {"resident_kib": {"before": 10, "end": 8_363}}, "T5 resource release"),
        ("churn", {"resident_kib": {"before": 0, "end": 0}}, "T5 resource release"),
        ("payload-visibility", {"idle_against_saturated": difference(0.05)}, "T2 payload independence"),
        ("payload-visibility", {"idle_against_saturated": difference(0.0, 0.05)}, "T2 payload independence"),
        ("payload-visibility", {"idle_against_saturated": difference(0.0, 0.0, 0.05)}, "T2 payload independence"),
        ("relay-flood", {"flooded": clients(40, 39)}, "Q1 admission"),
        ("relay-flood", {"quiet": clients(0)}, "Q1 admission"),
        ("relay-flood", {"attack": {"attempts": 500, "answered": 1}}, "Q1 admission"),
        ("relay-flood", {"attack": {"attempts": 0, "answered": 0}}, "Q1 admission"),
        ("relay-flood", {"established_circuit_survived": False}, "Q1 admission"),
        ("relay-crowd", {"crowds": [crowd(admitted=9)]}, "Q1 admission"),
        ("relay-crowd", {"crowds": [crowd(admitted=0)]}, "Q1 admission"),
        ("relay-crowd", {"crowds": [crowd(others=7)]}, "Q1 admission"),
        ("relay-churn", {"tasks_released": False}, "Q2 bounded resources"),
        ("relay-churn", {"share_after": 7}, "Q2 bounded resources"),
        ("relay-churn", {"resident_kib": {"before": 0, "end": 0}}, "Q2 bounded resources"),
        ("relay-shutdown", {"told": 15}, "Q3 failure"),
        ("relay-shutdown", {"serves_again": False}, "Q3 failure"),
    ],
)
def test_each_criterion_can_fail(name: str, change: dict, criterion: str) -> None:
    reports = copy.deepcopy(passing_reports())
    reports[name] |= change
    assert failures(reports) == {criterion}


def test_a_busy_host_cannot_fail_the_flood_but_can_pass_it() -> None:
    reports = passing_reports()
    reports["relay-flood"]["flooded"] = clients(40, 30)
    assert failures(reports) == {"Q1 admission"}
    assert failures(reports, quiet=False) == set()


@pytest.mark.parametrize(("name", "key"), [("relay-crowd", "crowds"), ("concurrent", "circuits")])
def test_a_report_without_any_result_fails(name: str, key: str) -> None:
    reports = passing_reports()
    reports[name][key] = []
    assert failures(reports) == {"complete run"}


def test_each_scenario_runs_in_the_test_that_knows_it() -> None:
    tests = {RUNNER.test_name(name).rsplit("::", 1)[1] for name in RUNNER.RELAY}
    assert tests == {"relay_matrix"}
    assert RUNNER.test_name("clear").endswith("::strict_transport_matrix")


def test_a_circuit_that_ended_before_the_observation_says_why() -> None:
    ended = circuit(
        "wan", survived=False, echoed_messages=0, to_relay=side(closures={"peer_too_fast": 1})
    )
    check = RUNNER.judge_delivery(ended)
    assert check.passed is False
    assert "close reason none, closures to_relay: {'peer_too_fast': 1}" in check.detail
    assert "closures" not in RUNNER.judge_delivery(circuit("wan")).detail


def test_one_failed_circuit_of_a_full_relay_fails() -> None:
    reports = passing_reports()
    reports["concurrent"]["circuits"][5]["survived"] = False
    assert failures(reports) == {"T3 delivery under faults"}


@pytest.mark.parametrize(
    ("load", "p99", "missed", "quiet"),
    [(4, 5_900, 0, True), (6, 5_900, 0, False), (4, 6_100, 0, False), (4, 5_900, 1, False)],
)
def test_the_host_control_needs_every_condition(
    load: float, p99: int, missed: int, quiet: bool
) -> None:
    timer = {"missed_slots": missed, "interval": {"p99_us": p99}}
    assert RUNNER.host_is_quiet(timer, load, 10)[0] is quiet


def test_only_a_complete_run_of_a_known_program_is_evidence() -> None:
    clean = {"commit": "0" * 40, "modified": False}
    timer = passing_reports()["host-timer"]
    complete = {
        "tier": "full",
        "status": 0,
        "built_here": True,
        "revisions": (clean, clean),
        "timer": timer,
    }
    assert RUNNER.evidence_problems(**complete) == []
    small = {"granted": 212_992, "wanted": 8_388_608}
    for change, problem in [
        ({"tier": "quick"}, "only a full run"),
        ({"status": 2}, "not every criterion"),
        ({"built_here": False}, "the program was given"),
        ({"revisions": (clean, clean | {"modified": True})}, "modified"),
        ({"revisions": (clean, clean | {"commit": "1" * 40})}, "the commit changed"),
        ({"timer": timer | {"receive_buffer_bytes": small}}, "receive buffer"),
        ({"timer": None}, "receive buffer"),
    ]:
        problems = RUNNER.evidence_problems(**(complete | change))
        assert len(problems) == 1 and problem in problems[0], problems


def test_the_built_program_is_found_among_the_messages_of_cargo() -> None:
    messages = [
        {"reason": "compiler-artifact", "profile": {"test": False}, "executable": "/a/build-script"},
        {"reason": "compiler-artifact", "profile": {"test": True}, "executable": None},
        {"reason": "compiler-artifact", "profile": {"test": True}, "executable": "/a/relay-tests"},
        {"reason": "build-finished", "success": True},
    ]
    lines = ["   Compiling", *map(json.dumps, messages)]
    assert RUNNER.test_program("\n".join(lines)) == Path("/a/relay-tests")
    with pytest.raises(RuntimeError, match="no test program"):
        RUNNER.test_program(lines[1])


def test_a_failing_binary_is_reported_and_never_becomes_evidence(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    binary = tmp_path / "binary"
    binary.write_text("#!/bin/sh\necho broken scenario\nexit 101\n", encoding="utf-8")
    binary.chmod(binary.stat().st_mode | stat.S_IXUSR)
    output = tmp_path / "report.json"

    # The real lookup reads the whole working tree.
    monkeypatch.setattr(RUNNER, "revision", lambda: {"commit": "0" * 40, "modified": False})
    monkeypatch.setattr(sys, "argv", ["runner", str(binary), "--output", str(output)])

    assert RUNNER.main() == 1
    assert "broken scenario" in capsys.readouterr().err
    report = json.loads(output.read_text(encoding="utf-8"))
    assert report["gate_evidence"] is False
    assert len(report["evidence_problems"]) == 4
    assert set(report["not_measured"]) == {"T6", "T7", "Q2", "Q3", "Q4", "Q5", "Q6"}
    assert not report["reports"]
