"""Storage arithmetic of the Taikai planner and its agreement with Torii."""

import importlib.util
import json
import math
import re
import subprocess
import sys
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/taikai_capacity.py"
SPEC = importlib.util.spec_from_file_location("taikai_capacity", SCRIPT)
assert SPEC and SPEC.loader
CAPACITY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CAPACITY)
# The ladder of go_live.py.
LADDER = [
    "--kbps", "720p=4000", "--kbps", "480p=2000", "--kbps", "audio=128",
    "--segment-duration-us", "1600000",
]


def cli(*args: str, status: int = 0) -> dict:
    result = subprocess.run(
        [sys.executable, str(SCRIPT), *args], text=True, capture_output=True, timeout=10,
    )
    assert result.returncode == status, (result.stdout, result.stderr)
    if status == 2:
        assert "error:" in result.stderr and "Traceback" not in result.stderr
        return {}
    return json.loads(result.stdout)


def test_constants_and_accounting_match_torii_and_the_publisher() -> None:
    def product(source: str, prefix: str) -> int:
        expr = source.split(prefix, 1)[1].splitlines()[0].strip().rstrip(";,")
        return math.prod(int(factor.replace("_", "")) for factor in expr.split("*"))

    quota = (ROOT / "crates/iroha_torii/src/da/source_quota.rs").read_text()
    assert product(quota, "const BLOCK: u64 =") == CAPACITY.BLOCK
    source = " ".join(quota.split())
    for fragment in (
        "let copied = sidecar_bytes .checked_mul(6) "
        ".and_then(|bytes| bytes.checked_add(manifest.chunks.len() as u64 * 96 * 3))",
        "(16 + copied.div_ceil(BLOCK)) * BLOCK",
        "let mut charge = 3 * BLOCK + evidence;",
        "self.total - self.total / 4",
        "let half = self.paid() / 2; if half > self.stream { half } else { self.stream }",
        "(u64::from(length).div_ceil(BLOCK) + 1) * BLOCK",
        "charge += extent(chunk.length);",
    ):
        assert fragment in source, fragment
    geometry = (ROOT / "crates/sorafs_manifest/src/da.rs").read_text()
    assert product(geometry, "const MAX_CHUNK_SIZE_BYTES: u32 =") == CAPACITY.MAX_LENGTH
    erasure = (ROOT / "crates/sorafs_car/src/da_commitments.rs").read_text()
    assert product(erasure, "const MAX_MANIFEST_CHUNK_COMMITMENTS: usize =") == CAPACITY.MAX_CHUNKS

    defaults = (ROOT / "crates/iroha_config/src/parameters/defaults.rs").read_text()
    for name, expected in (
        ("DA_SOURCE_STORAGE_BUDGET_BYTES", CAPACITY.DEFAULT_BUDGET),
        ("DA_STREAM_STORAGE_BUDGET_BYTES", CAPACITY.DEFAULT_STREAM_BUDGET),
    ):
        line = defaults.split(f"const {name}:", 1)[1].split(";", 1)[0]
        assert int(re.search(r"nonzero!\(([\d_]+)u64\)", line).group(1)) == expected
    for function, label in (
        ("da_replication_overrides", "BlobClass::TaikaiSegment,"),
        ("taikai_availability_overrides", "TaikaiAvailabilityClass::Hot,"),
    ):
        policy = defaults.split(f"fn {function}()", 1)[1].split(label, 1)[1]
        assert product(policy, "hot_retention_secs:") == CAPACITY.DEFAULT_HOT
        assert product(policy, "cold_retention_secs:") == CAPACITY.DEFAULT_COLD
    watcher = (ROOT / "crates/iroha_cli/src/commands/taikai.rs").read_text().split(
        "struct IngestWatchArgs", 1
    )[1]
    for field, expected in (
        ("segment_duration", CAPACITY.DEFAULT_SEGMENT_US),
        ("da_hot_retention_secs", CAPACITY.DEFAULT_HOT),
        ("da_cold_retention_secs", CAPACITY.DEFAULT_COLD),
    ):
        match = re.search(rf"default_value_t = ([\d_]+)\)\]\s+pub {field}:", watcher)
        assert match and int(match.group(1)) == expected
    publisher = (ROOT / "crates/iroha_cli/src/commands/taikai.rs").read_text()
    assert product(publisher, "const MIN_SHARD_BYTES: u32 =") == CAPACITY.MIN_SHARD
    assert product(publisher, "const MAX_SHARD_BYTES: u32 =") == CAPACITY.MAX_SHARD
    for field, expected in (
        ("da_data_shards", CAPACITY.DATA_SHARDS), ("da_parity_shards", CAPACITY.PARITY_SHARDS),
    ):
        assert re.search(rf"default_value_t = {expected}\)\]\s+pub {field}:", watcher)
    encoder = (ROOT / "sdk/examples/taikai_publisher/encode_cmaf.py").read_text()
    for name, rate in (rung.split("=") for rung in LADDER[1:6:2]):
        assert re.search(rf'"{name}": (\(\d+, \d+, )?{rate}\b', encoder), name


def test_small_fragments_use_small_shards_in_one_stripe() -> None:
    for length, size, data in (
        (1, 16, 1), (26_112, 16, 2), (163_840, 16, 10), (163_841, 32, 6),
        (816_000, 128, 7), (2_621_440, 256, 10), (2_621_441, 256, 11),
    ):
        shards = CAPACITY.fragment_shards(length)
        parity = 2 if data <= 10 else 4
        assert sum(shards[:data]) == length
        assert shards[data:] == [size * 1024] * parity
        assert max(shards) <= size * 1024


def test_each_shard_rounds_separately() -> None:
    # Three fixed blocks, sixteen for evidence, seven for its copies, and two per shard.
    assert CAPACITY.fragment_charge([1]) == CAPACITY.fragment_charge([4096]) == 28 * 4096
    assert CAPACITY.fragment_charge([4097, 1]) == 31 * 4096
    assert CAPACITY.fragment_charge([1], metadata=0) == 22 * 4096
    with pytest.raises(ValueError):
        CAPACITY.fragment_charge([1] * (CAPACITY.MAX_CHUNKS + 1))


def test_default_budgets_hold_a_continuous_ladder() -> None:
    report = cli(*LADDER)
    pair = sum(rung["charge_bytes"] for rung in report["renditions"].values())
    assert report["stream_peak_bytes"] == 2_250 * pair
    assert report["fits"]
    assert (report["streams_that_fit"], report["streams_per_account"]) == (5, 2)
    assert cli(*LADDER, "--streams", "2")["fits"]
    # Three streams need two accounts, five need three.
    for streams, accounts in (("3", "1"), ("5", "2")):
        report = cli(*LADDER, "--streams", streams, "--accounts", accounts, status=1)
        assert report["exceeded"] == ["account"]
        assert cli(*LADDER, "--streams", streams, "--accounts", str(int(accounts) + 1))["fits"]
    # A stream that outgrows its own share fails even on an otherwise empty operator.
    report = cli(*LADDER, "--retention-secs", "7200", status=1)
    assert report["exceeded"] == ["stream"] and report["streams_that_fit"] == 0
    assert report["streams_per_account"] == 0
    report = cli(*LADDER, "--streams", "6", "--accounts", "6", status=1)
    assert report["exceeded"] == ["operator"] and report["streams_that_fit"] == 5


def test_event_length_lag_and_reserved_storage_bound_the_peak(tmp_path: Path) -> None:
    path = tmp_path / "track.manifest.json"
    manifest = {
        "version": 1, "blob_class": {"class": "TaikaiSegment", "value": None},
        "retention_policy": {"hot_retention_secs": 5, "cold_retention_secs": 3},
        "chunks": [{"index": 0, "length": 4097}, {"index": 1, "length": 1}],
    }
    path.write_text(json.dumps(manifest))
    args = ["--manifest", f"test={path}", "--segment-duration-us", "1500000",
            "--finalized-lag-secs", "1"]
    peak = 4 * 31 * 4096
    # Paid streams may use three quarters of the budget, and only what is not reserved.
    for budget, reserved, fits in (
        (peak * 4 // 3, 0, True), (peak * 4 // 3 - 1, 0, False),
        (peak * 2, peak, True), (peak * 2, peak + 1, False),
    ):
        report = cli(*args, "--budget-bytes", str(budget), "--reserved-bytes", str(reserved),
                     "--stream-budget-bytes", str(peak), status=0 if fits else 1)
        assert report["renditions"]["test"]["peak_fragments"] == 4
        assert report["operator_peak_bytes"] == peak + reserved
        assert report["exceeded"] == ([] if fits else ["operator"])
        assert report["streams_that_fit"] == int(fits)
    assert cli(*args, "--duration-secs", "2")["stream_peak_bytes"] == peak // 2
    manifest["chunks"][1]["index"] = 0
    path.write_text(json.dumps(manifest))
    cli(*args, status=2)


@pytest.mark.parametrize("invalid", [
    [], ["--kbps", "test=0"], ["--kbps", "a=1", "--chunks", "a=1"], ["--chunks", "test=0"], ["--chunks", "test=2097153"], ["--chunks", "test=1,2,"],
    ["--chunks", "a=1", "--chunks", "a=1"], ["--chunks", "a=1", "--segment-duration-us", "0"],
    ["--chunks", "a=1", "--budget-bytes", "10"],
])
def test_invalid_inputs_fail_without_a_projection(invalid: list) -> None:
    cli(*invalid, status=2)
