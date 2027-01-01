"""Torii source quota arithmetic and drift checks for the Taikai planner."""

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


def cli(*args: str, status: int = 0) -> dict:
    result = subprocess.run(
        [sys.executable, str(SCRIPT), *args], text=True, capture_output=True, timeout=10,
    )
    assert result.returncode == status, (result.stdout, result.stderr)
    if status == 2:
        assert "error:" in result.stderr and "Traceback" not in result.stderr
        return {}
    return json.loads(result.stdout)


def test_constants_and_accounting_match_torii_and_watch() -> None:
    def product(source: str, prefix: str) -> int:
        expr = source.split(prefix, 1)[1].splitlines()[0].strip().rstrip(";,")
        return math.prod(int(factor) for factor in expr.split("*"))

    quota = (ROOT / "crates/iroha_torii/src/da/source_quota.rs").read_text()
    assert product(quota, "const MAX_TICKETS: usize =") == CAPACITY.MAX_TICKETS
    assert product(quota, "const BLOCK: u64 =") == CAPACITY.BLOCK
    assert product(quota, "const SHARE_OF_FREE: usize =") == CAPACITY.SHARE_OF_FREE
    for fragment in (
        "let mut charge = 2 * BLOCK;",
        "if taikai { charge += 2 * BLOCK;",
        "let bytes = u64::from(chunk.length).div_ceil(BLOCK) * BLOCK;",
        "charge += bytes + BLOCK;",
        "staging = staging.max(bytes + BLOCK);",
        "charge: charge + staging,",
        "own_tickets > 0 && (own_tickets + 1 > free_tickets * SHARE_OF_FREE || "
        "own_bytes.saturating_add(wanted.charge) > free_bytes.saturating_mul(SHARE_OF_FREE as u64))",
    ):
        assert fragment in " ".join(quota.split())
    geometry = (ROOT / "crates/sorafs_manifest/src/da.rs").read_text()
    assert product(geometry, "const MAX_CHUNK_SIZE_BYTES: u32 =") == CAPACITY.MAX_LENGTH
    erasure = (ROOT / "crates/sorafs_car/src/da_commitments.rs").read_text()
    assert product(erasure, "const MAX_MANIFEST_CHUNK_COMMITMENTS: usize =") == CAPACITY.MAX_CHUNKS

    defaults = (ROOT / "crates/iroha_config/src/parameters/defaults.rs").read_text()
    line = defaults.split("const DA_SOURCE_STORAGE_BUDGET_BYTES:", 1)[1].splitlines()[0]
    assert int(re.search(r"nonzero!\(([\d_]+)u64\)", line).group(1)) == CAPACITY.DEFAULT_BUDGET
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


def test_each_extent_rounds_separately_and_largest_is_staged() -> None:
    assert CAPACITY.ticket_charge([1]) == CAPACITY.ticket_charge([4096]) == 32_768
    assert CAPACITY.ticket_charge([4097, 1]) == 49_152
    with pytest.raises(ValueError):
        CAPACITY.ticket_charge([1] * (CAPACITY.MAX_CHUNKS + 1))


def test_producer_share_is_the_most_that_torii_admits() -> None:
    assert CAPACITY.producer_share(100, 0) == CAPACITY.producer_share(100, 1) == 100
    factor = CAPACITY.SHARE_OF_FREE
    for free in range(200):
        share = CAPACITY.producer_share(free, 2)
        assert share <= factor * (free - share)
        assert share + 1 > factor * (free - share - 1)


def test_representative_ladder_and_explicit_shorter_policy() -> None:
    args = [
        "--streams", "30",
        "--chunks", "720p=262144,262144,262144,262144,37849,262144,262144",
        "--chunks", "480p=262144,198352,262144,262144",
    ]
    report = cli(*args, status=1)
    assert report["tickets_per_second"] == 30
    assert report["renditions"]["720p"]["charge_bytes"] == 1_925_120
    assert report["renditions"]["480p"]["charge_bytes"] == 1_286_144
    assert report["required_peak"] == {"tickets": 36_288_000, "bytes": 58_265_174_016_000}
    assert report["exceeded"] == ["bytes", "tickets"]
    assert report["continuous_first_incomplete_batch"] == {"at_us": 66_000_000, "limits": ["bytes"]}
    assert report["max_whole_streams_per_spool"] == 0
    assert report["minimum_independent_spools"] is None

    # Dividing total bytes by the producer's share suggests nine. Keeping each
    # stream's two renditions together takes ten independent spools.
    event = cli(*args, "--duration-secs", "600", status=1)
    assert event["per_stream_peak"] == {"tickets": 600, "bytes": 963_379_200}
    assert event["stream_capacity_by_limit"] == {"bytes": 3, "tickets": 5}
    assert event["max_whole_streams_per_spool"] == 3
    assert event["minimum_independent_spools"] == 10

    report = cli(*args, "--hot-retention-secs", "20", "--cold-retention-secs", "60",
                 "--finalized-lag-secs", "4")
    assert report["required_peak"] == {"tickets": 1_920, "bytes": 3_082_813_440}
    assert report["continuous_first_incomplete_batch"] is None
    assert report["producer_share"] == {"tickets": 3_072, "bytes": 3_221_225_472}
    assert report["max_whole_streams_per_spool"] == 31
    assert report["minimum_independent_spools"] == 1


def test_each_spool_accounts_for_existing_reservations_before_placing_streams() -> None:
    args = ["--chunks", "a=1", "--streams", "5", "--duration-secs", "4",
            "--reserved-bytes", "100", "--reserved-tickets", "4090"]
    event = cli(*args, "--budget-bytes", "349626", status=1)
    assert event["per_stream_peak"] == {"tickets": 2, "bytes": 65_536}
    assert event["stream_capacity_by_limit"] == {"bytes": 4, "tickets": 2}
    assert event["minimum_independent_spools"] == 3
    # One byte short after the per-spool reservation makes placement impossible.
    event = cli(*args, "--budget-bytes", "87481", status=1)
    assert event["stream_capacity_by_limit"] == {"bytes": 0, "tickets": 2}
    assert event["minimum_independent_spools"] is None
    assert cli(*args, "--budget-bytes", "87482", status=1)["minimum_independent_spools"] == 5


def test_ticket_ceiling_no_clock_and_bounded_event() -> None:
    args = ["--chunks", "a=1", "--no-finality", "--hot-retention-secs", "1",
            "--cold-retention-secs", "1", "--reserved-tickets", "4095"]
    report = cli(*args, status=1)
    assert report["saturation_persists_without_finality"] and report["required_peak"] is None
    assert report["per_stream_peak"] is None and report["minimum_independent_spools"] is None
    assert report["max_whole_streams_per_spool"] == 0
    assert report["continuous_first_incomplete_batch"] == {"at_us": 2_000_000, "limits": ["tickets"]}
    report = cli(*args, "--duration-secs", "2")
    assert report["fits"] and report["required_peak"]["tickets"] == 4096
    assert report["max_whole_streams_per_spool"] == report["minimum_independent_spools"] == 1
    assert cli(*args, "--duration-secs", "3", status=1)["exceeded"] == ["tickets"]


def test_manifest_policy_clock_offsets_and_budget_boundary(tmp_path: Path) -> None:
    path = tmp_path / "track.manifest.json"
    manifest = {
        "version": 1, "blob_class": {"class": "TaikaiSegment", "value": None},
        "issued_at_unix": 123,
        "retention_policy": {"hot_retention_secs": 5, "cold_retention_secs": 3},
        "chunks": [{"index": 0, "length": 4097}, {"index": 1, "length": 1}],
    }
    path.write_text(json.dumps(manifest))
    args = ["--manifest", f"test={path}", "--issued-ahead-secs", "1", "--finalized-lag-secs", "1",
            "--reserved-bytes", "100", "--segment-duration-us", "1500000"]
    # Five tickets of 49,152 bytes are three quarters of what others leave free.
    assert cli(*args, "--budget-bytes", "327780")["required_peak"] == {"bytes": 245860, "tickets": 5}
    assert cli(*args, "--budget-bytes", "327779", status=1)["exceeded"] == ["bytes"]
    manifest["chunks"][1]["index"] = 0
    path.write_text(json.dumps(manifest))
    cli(*args, status=2)


@pytest.mark.parametrize("invalid", [
    [], ["--chunks", "test=0"], ["--chunks", "test=2097153"], ["--chunks", "test=1,2,"],
    ["--chunks", "a=1", "--chunks", "a=1"], ["--chunks", "a=1", "--segment-duration-us", "0"],
    ["--chunks", "a=1", "--finalized-lag-secs", "0", "--no-finality"],
])
def test_invalid_inputs_fail_without_a_projection(invalid: list) -> None:
    cli(*invalid, status=2)
