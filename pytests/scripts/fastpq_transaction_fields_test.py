"""Exercise the transaction record extraction and fault-sensitive comparison."""

import importlib
import os
from pathlib import Path
import shutil
import subprocess

import pytest


@pytest.fixture(scope="module")
def replay():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_transaction_fields")


@pytest.fixture(scope="module")
def traces(replay):
    if not shutil.which("rustc"):
        pytest.skip("requires rustc")
    cases = list(replay.fixtures())
    data = "".join(" ".join(map(str, row)) + "\n" for _, row in cases)
    return cases, data, replay.run_rust(data)


def test_live_record_walkers_are_extracted(replay):
    rust = replay.rust_source()
    signed = (replay.ROOT / replay.SIGNED).read_text(encoding="utf-8")
    core = (replay.ROOT / replay.CORE).read_text(encoding="utf-8")
    for key in ("impl TransactionFields<",
                "impl<'a> norito::core::DecodeFromSlice<'a> for model::TransactionPayload {",
                "impl<'a> norito::core::DecodeFromSlice<'a> for model::SignedTransaction {"):
        assert replay.item(signed, key) in rust
    for key in ("impl SliceRecordDecoder<", "fn take_prefixed_slice(", "fn read_charged_field_len(",
                "fn decode_field_with_slice_decoder<", "fn leave_payload(", "fn charge_atomic_budget("):
        assert replay.item(core, key) in rust


def test_missing_reordered_or_partial_traces_fail(replay):
    cases = [("first", ()), ("second", ())]
    rows = ["0 " * 11 + str(n) for n in range(2)]
    replay.compare(cases, rows, rows)
    for left, right in (([], []), (rows, rows[::-1]), (rows, rows[:1]), (["0"] * 2, ["0"] * 2)):
        with pytest.raises(ValueError):
            replay.compare(cases, left, right)


def test_records_preserve_guards_consumption_and_effects(traces):
    cases, _, rows = traces
    assert len(cases) == len(set(name for name, _ in cases)) == 1058
    parsed = {}
    for (name, _), line in zip(cases, rows, strict=True):
        values = list(map(int, line.split()))
        parsed[name] = values[:5], [values[i:i+7] for i in range(5, len(values), 7)]
    for flags in (0, 2, 130):
        switched = 0 if flags else 2
        for signed in (0, 1):
            def get(label):
                return parsed[f"{flags}/{signed}/{label}"]

            width = 1 if flags else 8
            payload_len = 18 + 9 * width
            size = payload_len + (5 + 4 * width if signed else 0)
            cost = 18 + (payload_len + 5 if signed else 0)
            summary, events = get("exact")
            assert summary == [0, size, switched if signed else 255, size, cost]
            children = [e[0] for e in events if e[0]]
            payload = list(range(5, 15))
            assert children == ([1, *payload, 3, 4] if signed else payload)
            assert sum(e[0] == 0 for e in events) == (13 if signed else 9)
            bind = next(e for e in events if e[0] == 14)
            assert bind[3:5] == [flags if signed else 255, payload_len]
            assert bind[-1] == sum(3 * i * 64**(13-i) for i in range(5, 14))
            assert next(e for e in events if e[0] == 9)[3] == flags
            assert get("bind-failure")[0][0] == (4 if signed else 5)
            assert get("trailing-before-bind")[0][0] == (4 if signed else 1)
            assert get("trailing")[0][0] == 1
            assert get("child-refusal")[0][0] == 4
            assert get(f"live-{cost}")[0][0] == 3
            assert get(f"live-{cost+1}")[0][-1] == cost + 1
            assert get("child-8-1")[0][0] == 4
            assert get("child-8-2")[0][0] == (4 if signed else 1)
            assert get("child-11-3")[0][0] == (4 if signed else 1)
            assert all(get(f"cut-{i}")[0][0] != 0 for i in range(size))
            other, layout = get("live-layout")
            assert other == summary
            assert next(e for e in layout if e[0] == 10)[3] == switched
            assert all(e[-1] == flags for e in layout if e[0] == 0)


def test_compiled_lean_agrees(replay, traces):
    paths = os.environ.get("LEAN_PATH", "").split(os.pathsep)
    if not shutil.which("lean") or not any((Path(p) / "FastpqTransactionFields.olean").exists()
                                          for p in paths):
        pytest.skip("requires matching lean and FastpqTransactionFields.olean on LEAN_PATH")
    cases, data, rust = traces
    lean = subprocess.check_output(["lean", "-j1", "--run", replay.LEAN], input=data, text=True)
    replay.compare(cases, rust, lean.splitlines())
