"""Check payment reader inputs, counter comparisons and ordered Rust trace replay."""

import importlib
import os
from pathlib import Path
import subprocess
import sys
from unittest.mock import Mock

import pytest


@pytest.fixture(scope="module")
def costs():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_child_costs")


@pytest.mark.parametrize(("length", "header"), [
    (0, "00"), (127, "7f"), (128, "8001"), (411, "9b03"), (16384, "808001"),
])
def test_compact_fields(costs, length, header):
    field = b"x" * length
    framed = costs.wrap(field)
    assert isinstance(framed, bytes)
    assert framed == bytes.fromhex(header) + field
    assert costs.parts(framed + b"\x00", 2) == [field, b""]


@pytest.mark.parametrize("wire", [
    b"", b"\x80", b"\x80\x00", b"\x02x", b"\x00x", b"\x80" * 10 + b"\x00",
])
def test_invalid_field(costs, wire):
    with pytest.raises(ValueError):
        costs.parts(wire, 1)


def test_field_length_overflow(costs):
    with pytest.raises(ValueError, match="compact length overflow"):
        costs.parts(b"\x80" * 9 + b"\x02", 1)  # 2**64


def test_metadata_utf8_framing(costs):
    assert costs.metadata([]) == bytes(8)
    assert costs.metadata([("é", '"東"')]) == bytes.fromhex(
        "0100000000000000 0c 03 02 c3a9 07 06 05 22 e69db1 22")


@pytest.fixture
def signed(costs):
    raw = costs.wire(costs.FIXTURE.read_text())
    return f"fixture\t{raw.hex()}\t{raw[143:554].hex()}\t646\t501\t-\t-\n"


def test_signed_children(costs, signed):
    result = costs.bodies(signed)
    assert len(result) == 15
    assert [len(result["fixture" + k]) for k in "IFMT"] == [257, 16, 8, 606]
    assert result["fixtureT"] == costs.wire(costs.FIXTURE.read_text())[1:]
    assert result["fixtureM"] == bytes(8)
    assert result["scalarM"] == costs.metadata([("note", "0")])
    assert result["deepM"] != result["escapeM"]
    for n in (2, 5, 11, 12, 18):
        data = result[f"map{n}M"]
        assert int.from_bytes(data[:8], "little") == n
        assert len(costs.parts(data[8:], n)) == n


def test_bad_signed_samples(costs, signed):
    tx, payload = signed.split("\t")[1:3]
    for bad in ("no fields", signed + signed, signed.replace(tx, "02" + tx[2:]),
                signed.replace(tx, "zz"), signed.replace(f"\t{payload}\t", "\t00\t")):
        with pytest.raises(ValueError):
            costs.bodies(bad)


def test_probe_coverage_and_body_reuse(costs):
    samples = {name: bytes([i, 255]) for i, name in enumerate(costs.EDGES)}
    rows = costs.probes(samples).splitlines()
    assert len(samples) == 47
    assert len(rows) == len({r.split()[0] for r in rows}) == 6308
    seen = set()
    for row in rows:
        name, kind, *caps, data = row.split()
        sample, case = name.split("-", 1)
        assert kind == sample[-1]
        assert len(caps) == 5
        if sample not in seen:
            assert case == "trace" and costs.Caps(*map(int, caps)) == costs.Caps()
            assert bytes(map(int, data.split(","))) == samples[sample]
            seen.add(sample)
        else:
            assert case != "trace" and data == "-"
    assert seen == samples.keys()
    assert "fixtureT-allocated-2713 T 1048576 1048576 1048576 2713 256 -" in rows
    assert "feesF-joint-31 F 2 127 2 278 6 -" in rows
    assert "fixtureM-joint-3 M 0 8 0 0 1 -" in rows
    for bad in ({}, {**samples, "extraM": b"0"}):
        with pytest.raises(ValueError, match="payment samples"):
            costs.probes(bad)


def test_trace_preserves_zeros_and_order(costs):
    log = ("@begin empty\n@F 16\n@D 3\n@E 0\n@B 0\n@B 0\n@end empty\n"
           "@begin fees\n@S 2\n@E 2\n@B 2\n@B 32\n@end fees\n")
    assert costs.events(log) == {"empty": ["E0", "B0", "B0"], "fees": ["E2", "B2", "B32"]}


@pytest.mark.parametrize("bad", [
    "", "@E 1", "@end a", "@begin a", "@begin a\n@end b", "@begin a\n@begin b",
    "@begin a\n@end a\n@begin a\n@end a", "@begin a\n@E -1\n@end a",
    "@begin a\n@X 0\n@end a", "@begin a\n@B 1 2\n@end a",
])
def test_trace_requires_complete_records(costs, bad):
    with pytest.raises(ValueError):
        costs.events(bad)


INPUTS = "feesF-trace F 2 127 2 278 6 0,1\nfeesF-allocated-277 F 2 127 2 277 6 -\n"
PASS = "feesF-trace 1 2 278"
FAIL = "feesF-allocated-277 0 2 270"
ORDER = "E2 B2 B32 B50 B50 B128 B8 B8"
RUST = f"{PASS}\n{FAIL}\n"
LEAN = f"{PASS} {ORDER}\n{FAIL}\n"
TRACED = {"feesF-trace": ORDER.split()}


def test_validate_partial_debits(costs):
    summary = "Matched 2 reader returns, 1 accepted and 1 refused."
    assert costs.validate(INPUTS, RUST, LEAN, None) == summary
    assert costs.validate(INPUTS, RUST, LEAN, TRACED) == (
        summary + " Matched 8 ordered debits across 1 traces.")
    for bad in (LEAN.replace("270", "269"), LEAN.replace(ORDER, ""),
                LEAN.replace(FAIL, FAIL + " B8"), LEAN + "extra\n", ""):
        with pytest.raises(ValueError):
            costs.validate(INPUTS, RUST, bad, TRACED)
    for bad in ({}, {"feesF-trace": ORDER.split()[::-1]}, {**TRACED, "other": []}):
        with pytest.raises(ValueError):
            costs.validate(INPUTS, RUST, LEAN, bad)


def test_validation_requires_plausible_matching_returns(costs):
    for before, after in [("0 2 270", "1 2 270"), ("2 270", "2 278"), ("2 270", "-1 0"),
                          ("2 278", "2 277"), ("feesF-trace", "mislabelled")]:
        with pytest.raises(ValueError):
            costs.validate(INPUTS, RUST.replace(before, after), LEAN.replace(before, after), None)
    for bad in (INPUTS.replace(" F ", " I "), INPUTS.replace("6 0,1", "0,1"),
                INPUTS.replace("6 0,1", "6 7 0,1")):
        with pytest.raises(ValueError):
            costs.validate(bad, RUST, LEAN, None)
    with pytest.raises(ValueError, match="unmatched"):
        costs.validate("", "", "", None)


def test_compile_reader_requires_unique_model(costs, tmp_path, monkeypatch):
    build = Mock()
    monkeypatch.setattr(costs, "libraries", lambda _: ["-L", "dependency=libs"])
    monkeypatch.setattr(costs, "build_output", build)
    binary = tmp_path / "plain"
    with pytest.raises(ValueError, match="iroha_model_base"):
        costs.compile_reader(tmp_path, "reader.rs", binary)
    model = tmp_path / "libiroha_model_base-one.rlib"
    model.touch()
    costs.compile_reader(tmp_path, "reader.rs", binary)
    build.assert_called_once_with([
        "rustc", "--edition=2024", "-L", "dependency=libs", "--extern",
        f"iroha_model_base={model.resolve()}", str(costs.TOOLS / "reader.rs"), "-o", str(binary),
    ])
    (tmp_path / "libiroha_model_base-two.rlib").touch()
    with pytest.raises(ValueError, match="iroha_model_base"):
        costs.compile_reader(tmp_path, "reader.rs", binary)
    assert build.call_count == 1


def test_invalid_limits(costs):
    for value in (-1, 1 << 64):
        with pytest.raises(ValueError, match="limit out of range"):
            costs.validate(INPUTS.replace("6 0,1", f"{value} 0,1"), RUST, LEAN, None)


@pytest.mark.parametrize("trace_mode", ["off", "matched", "divergent"])
def test_compare_isolates_rust_answers(costs, tmp_path, monkeypatch, signed, trace_mode):
    compile_reader = Mock()
    monkeypatch.setattr(costs, "compile_reader", compile_reader)
    monkeypatch.setattr(costs, "probes", lambda _: INPUTS)
    seen = []

    def execute(command, **kwargs):
        name = Path(command[0]).name
        seen.append(name)
        if name == "oracle":
            assert Path(command[1]).stat().st_size == 607 and command[2] == "--limbs"
            return signed
        if name == "plain":
            assert kwargs["input"] == INPUTS
            return RUST
        assert name == "lean"
        folder = Path(kwargs["env"]["FASTPQ_CHILD_COSTS"])
        assert (folder / "child-input.txt").read_text() == INPUTS
        assert sorted(p.name for p in folder.iterdir()) == ["child-input.txt", "tx.bin"]
        return LEAN

    def trace(command, **kwargs):
        assert Path(command[0]).name == "traced"
        assert kwargs["input"] == INPUTS.splitlines(True)[0]
        seen.append("traced")
        events = "".join(f"@{item[0]} {item[1:]}\n" for item in ORDER.split())
        log = f"@begin feesF-trace\n{events}@end feesF-trace\n"
        output = PASS if trace_mode == "matched" else FAIL
        return subprocess.CompletedProcess(command, 0, output + "\n", log)

    monkeypatch.setattr(costs.subprocess, "check_output", execute)
    monkeypatch.setattr(costs.subprocess, "run", trace)
    out = tmp_path / "results"
    deps = tmp_path / "normal"
    traced = None if trace_mode == "off" else tmp_path / "instrumented"
    if trace_mode == "divergent":
        with pytest.raises(ValueError, match="ordinary Rust disagree"):
            costs.compare(deps, traced, out)
        assert seen == ["oracle", "plain", "traced"]
        assert not out.exists()
        return
    costs.compare(deps, traced, out)
    assert [call.args[0] for call in compile_reader.call_args_list] == (
        [deps, deps, traced] if traced else [deps, deps])
    assert seen == (["oracle", "plain", "traced", "lean"] if traced else ["oracle", "plain", "lean"])
    assert (out / "child-whole.txt").read_text() == RUST
    assert (out / "child-lean.txt").read_text() == LEAN
    assert (out / "child-signed.tsv").read_text() == signed
    assert (out / "child-events.txt").exists() == bool(traced)


def test_cli_inputs(costs, monkeypatch, tmp_path):
    compare = Mock()
    monkeypatch.setattr(costs, "compare", compare)
    monkeypatch.setattr(sys, "argv", ["child-costs"])
    for key in ("LEAN_PATH", "FASTPQ_REVEAL_DEPS", "FASTPQ_TRACE_DEPS"):
        monkeypatch.delenv(key, raising=False)
    with pytest.raises(SystemExit, match="2"):
        costs.main()
    monkeypatch.setenv("FASTPQ_REVEAL_DEPS", str(tmp_path))
    with pytest.raises(SystemExit, match="2"):
        costs.main()
    compare.assert_not_called()
    monkeypatch.setenv("LEAN_PATH", str(tmp_path))
    costs.main()
    compare.assert_called_once_with(tmp_path, None, None)
    monkeypatch.setenv("FASTPQ_TRACE_DEPS", str(tmp_path / "trace"))
    costs.main()
    compare.assert_called_with(tmp_path, tmp_path / "trace", None)
    monkeypatch.setattr(sys, "argv", [
        "child-costs", "--deps", "deps", "--trace-deps", "instrumented", "--output", "out",
    ])
    costs.main()
    compare.assert_called_with(Path("deps"), Path("instrumented"), Path("out"))


def test_live_cli(costs, tmp_path):
    paths = os.getenv("LEAN_PATH", "").split(os.pathsep)
    if not os.getenv("FASTPQ_REVEAL_DEPS") or not any(
            p and (Path(p) / "FastpqPaymentSchedule.olean").is_file() for p in paths):
        pytest.skip("requires current Rust libraries and compiled payment modules")
    result = subprocess.run(
        [sys.executable, "-B", costs.__file__, "--output", str(tmp_path)],
        text=True, stdout=subprocess.PIPE, check=True,
    )
    report = "Matched 6308 reader returns, 570 accepted and 5738 refused."
    if os.getenv("FASTPQ_TRACE_DEPS"):
        report += " Matched 1321 ordered debits across 47 traces."
        records = costs.events((tmp_path / "child-events.txt").read_text())
        assert records["feesF-trace"] == ORDER.split()
        assert records["fixtureF-trace"] == ["E0", "B0", "B0", "B0"]
    else:
        assert not (tmp_path / "child-events.txt").exists()
    assert result.stdout.strip() == report
    assert (tmp_path / "child-comparison.log").read_text() == report + "\n"
    whole = (tmp_path / "child-whole.txt").read_text().splitlines()
    schedule = (tmp_path / "child-lean.txt").read_text().splitlines()
    assert len(whole) == 6308
    assert whole == [" ".join(row.split()[:4]) for row in schedule]
    assert f"{PASS} {ORDER}" in schedule and FAIL in schedule
    assert "fixtureT-allocated-2713 0 462 2682" in whole
    assert "scopedT-depth-5 0 443 3208" in whole
    assert "map12M-trace 1 12 3048" in whole
