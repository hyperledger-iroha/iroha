#!/usr/bin/env python3
"""Sumeragi multilane scaling gate: lane sweep against the global execution ceiling.

Release requirement F13 (``specs/first_release_completion_goals.md``, "Scaling"). Lanes add
admission and certification capacity, not execution capacity: every merged transaction executes
serially on the global chain, whose ceiling is its block input slots per block cadence whatever
the lane count (``specs/sumeragi_lanes.md`` §0). The gate runs five pairs at one fixed offered
load above that ceiling: each variant's median committed throughput within 1/10 of the ceiling,
the four-lane median at least 9/10 of the one-lane median and its pooled p95 commit latency at
most 5/4 of it, with complete resource maxima through drain. Lanes are those of
``specs/sumeragi_lanes.md``: the ``one_lane`` run is a chain with lane 0 only; the
``four_lane`` run sets a governed ``sumeragi_lane_policy`` with fixed lanes 1, 2 and 3 (every
validator in each pinned committee, data space 0) and routes load account ``i`` to lane
``i mod 4``, so each lane carries a quarter of the same workload.

The ceiling of a run is ``input_slots * 1000 / block_cadence_ms`` transactions per second:
``sumeragi_global_work_input_slots`` from every validator's preflight ``/metrics`` capture (all
validators must agree) and ``block_cadence_ms`` from the committed chain parameters.
Run a separate diagnostic with ``--load-profile proportional`` and a fresh output directory.
Its ten-run ledger uses a per-lane rate, offering four times as many transactions per second
on four lanes. It reports throughput and p95 ratios without applying the fixed-load thresholds.
Exit 0 requires complete measurements and a common ceiling. Only the fixed profile can qualify
F13. Real-peer measurements of both profiles remain open (roadmap N12).

Every run is a fresh ``kagami localnet`` of four validators (the network launcher of
``scripts/sumeragi_soak.py``). The gate registers and funds the load accounts, applies the lane
policy (``four_lane``) and waits until every validator runs every lane instance, then collects
the load with ``iroha tx load``: an open-loop schedule at a fixed offered rate
(warmup, drain, measurement, drain), every request StateApplied globally and on a local
observer, with fixed-cadence resource captures of every validator (RSS, queue, Kura inventory,
``/status`` and ``/metrics`` bodies) by ``scripts/nexus/resource_probe_worker.py`` under the
ten-run evidence ledger of ``scripts/nexus/resource_evidence_budget.py``. The two networks of
each pair share fresh fixture identities independent of the recorded workload seed. The gate
keeps generated signing material, configs and raw daemon logs in a private temporary directory
outside the report. With ``--keep-state``, only the validators' state directories are moved to a
separate private directory whose path is recorded in ``run.json``.
After shutdown, the console reports numeric phase summaries for the load command's
wall-clock interval. These diagnostics are independent of the evidence ledger and verdict.

Measurements (all exact rationals):

* committed throughput of a run: measurement requests StateApplied before the end of the
  measurement window, per second of the window (requests applied during the drain count
  against throughput and are kept in the latency sample);
* commit latency of a request: global StateApplied observation minus its offer, both on the
  collector's monotonic clock (resolution: the status poll interval);
* per variant: the median run throughput and the pooled nearest-rank p95 latency;
* the fixed-load verdict: every run reports the same global ceiling and the offered rate is at least that
  ceiling; each variant's median within 1/10 of the ceiling; four-lane median / one-lane
  median >= 9/10 and four-lane p95 / one-lane p95 <= 5/4; every run complete (at least 100
  measurement requests, all applied, every resource sample complete through drain); every
  four-lane run's lanes carried the load (merged lane frontiers advanced and lane instances
  applied blocks); nodes' own counters are reported (``txs_approved`` of ``/status`` between
  the captures at the start and end of the window).

The verdict is written as ``verdict.json``; the exit status is 0 when every criterion holds, 1
when a criterion fails or a run fails, 2 on a harness error. SIGTERM or SIGHUP stops the
validators, removes the private directory and ends the gate with status 128 plus the signal
number, without a verdict. A run with fewer than five pairs
is a partial verdict that can never qualify the release (``release_qualifying``). The
drain window must let the backlog above the ceiling settle (``iroha tx load`` fails the run
otherwise).

Typical runs (the bootstrap localnet ceiling is 11 input slots per 1 s block, 11 tx/s; the
offered rate must exceed it and the drain must clear the backlog above it)::

    cargo build --release -p irohad --bin iroha3d -p iroha_kagami --bin kagami -p iroha_cli --bin iroha
    python3 scripts/sumeragi_scaling_gate.py --bin-dir target/release \\
        --offered-load-tps 15 --warmup 8 --out artifacts/sumeragi-scaling/gate
    # A short partial run (one pair) on a development machine.
    python3 scripts/sumeragi_scaling_gate.py --bin-dir target/debug --pairs 1 \\
        --offered-load-tps 15 --warmup 8 --measurement 40 --drain 40 \\
        --out artifacts/sumeragi-scaling/smoke
    # A separate diagnostic at 4 and 16 TPS.
    python3 scripts/sumeragi_scaling_gate.py --bin-dir target/release --load-profile proportional \\
        --out artifacts/sumeragi-scaling/proportional
    # Recompute the verdict of a finished run from its files.
    python3 scripts/sumeragi_scaling_gate.py --analyze artifacts/sumeragi-scaling/gate

The resource probe samples processes through Darwin ``libproc``; other hosts fail closed at the
probe admission (``scripts/nexus/resource_process.py``).
"""

from __future__ import annotations

import argparse
import base64
import dataclasses
import hashlib
import json
import os
import re
import secrets
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
import time
from dataclasses import dataclass
from fractions import Fraction
from pathlib import Path
from typing import Any, Iterable, Mapping, Optional, Sequence

SCRIPT_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parent
NEXUS_DIR = SCRIPT_DIR / "nexus"
sys.path.insert(0, str(SCRIPT_DIR))
sys.path.insert(0, str(NEXUS_DIR))

import resource_evidence_budget as budget  # noqa: E402
import resource_probe as probe  # noqa: E402
import sumeragi_soak as soak  # noqa: E402
import sumeragi_soak_logs as soak_logs  # noqa: E402
import sumeragi_transfer_phases as phases  # noqa: E402

PLAN_SCHEMA = "iroha.sumeragi.scaling.plan.v1"
RUN_SCHEMA = "iroha.sumeragi.scaling.run.v1"
VERDICT_SCHEMA = "iroha.sumeragi.scaling.verdict.v1"
# Written by `iroha tx load` (crates/iroha_cli/src/transaction_load.rs).
TRACE_SCHEMA = "iroha.sumeragi.scaling.trace.v1"
JOURNAL_SCHEMA = "iroha.sumeragi.scaling.collector_journal.v1"
LOAD_RECEIPT_OPERATION = "transaction_load"
# Resource probe protocol (scripts/nexus/resource_probe_worker.py).
PROBE_CONFIG_SCHEMA = "iroha.sumeragi.resource_probe.config.v1"
CAPTURE_SCHEMA = "iroha.sumeragi.resource_probe.capture.v1"
WORKER_SOURCES = (
    "resource_probe_worker.py",
    "resource_probe.py",
    "resource_process.py",
    "resource_evidence_budget.py",
    "kura_resource_metrics.py",
)

NS = 1_000_000_000
MIB = 1024 * 1024
VALIDATORS = 4
PAIRS = budget.PAIR_COUNT
VARIANTS = ("one_lane", "four_lane")
LANES = {"one_lane": 1, "four_lane": 4}
# Lanes may cost at most a tenth of the one-lane committed throughput (they add no execution).
MIN_THROUGHPUT_RATIO = Fraction(9, 10)
MAX_P95_LATENCY_RATIO = Fraction(5, 4)
# Each variant's median committed throughput lies within this fraction of the global ceiling.
CEILING_TOLERANCE = Fraction(1, 10)
# The committed block input slots (`specs/telemetry.md`, Global work).
INPUT_SLOTS_METRIC = "sumeragi_global_work_input_slots"
MIN_LATENCY_SAMPLES = 100
MAX_ACCOUNTS = 64
MAX_EFFECTS_PER_ACCOUNT = 1024
# Matches transaction_load::workload::ACCOUNT_SELECTION in the CLI journal.
ACCOUNT_SELECTION = (
    "(zero_based_cohort_sequence + first8le(sha256(scaling-account-offset-v1:seed))) modulo pool_length"
)
MAX_REQUESTS = 1_000_000
LANE_POLICY_PARAMETER = "sumeragi_lane_policy"
# The model-owned `SumeragiLanePolicy::for_chain` bounds of a chain's first lane policy.
LANE_ANCHOR_FRESHNESS = 16
LANE_MAX_MERGE_BLOCKS = 16
LANE_STALL_WINDOW = 64
LANE_DATASPACE = 0

EXIT_OK = 0
EXIT_FAIL = 1
EXIT_HARNESS = 2

_DECIMAL_RE = re.compile(r"^(0|[1-9][0-9]{0,11})(\.[0-9]{1,9})?$")
_HEX64_RE = re.compile(r"^[0-9a-f]{64}$")


class Termination:
    """SIGTERM and SIGHUP end the run the way an exception or Ctrl-C does.

    Python's default action for these signals ends the process at once and skips every
    ``finally``, so the private runtime directory of a run (generated keys, client configs and
    the account seed file) would outlive a terminated gate. Inside this context the first such
    signal raises ``SystemExit(128 + signal number)`` in the main thread, and the ``finally``
    blocks stop the validators and remove the private files as they do for any exception.
    Later termination signals are ignored, because the cleanup that the first one started has
    to finish. A runtime directory whose own removal the signal interrupted is removed when the
    context exits. A signal that is ignored on entry (``nohup``) stays ignored, and the exit
    status of a run that receives no signal is unchanged.
    """

    SIGNALS = tuple(getattr(signal, name) for name in ("SIGTERM", "SIGHUP") if hasattr(signal, name))

    def __init__(self) -> None:
        self.signum: Optional[int] = None
        self._previous: dict[int, Any] = {}
        self._private: set[Path] = set()

    def __enter__(self) -> "Termination":
        self.signum = None
        self._private.clear()
        # Only the main thread may install handlers, and only it runs them.
        if threading.current_thread() is threading.main_thread():
            for signum in self.SIGNALS:
                if signal.getsignal(signum) != signal.SIG_IGN:
                    self._previous[signum] = signal.signal(signum, self._handle)
        return self

    def __exit__(self, *_exc: Any) -> None:
        if self.signum is not None:
            # Termination signals are ignored by now, so these removals run to the end.
            for directory in sorted(self._private):
                shutil.rmtree(directory, ignore_errors=True)
            self._private.clear()
        for signum, handler in self._previous.items():
            signal.signal(signum, signal.SIG_DFL if handler is None else handler)
        self._previous.clear()

    def _handle(self, signum: int, _frame: Any) -> None:
        for installed in self._previous:
            signal.signal(installed, signal.SIG_IGN)
        self.signum = signum
        raise SystemExit(128 + signum)

    def reraise(self) -> None:
        """Raise the exit again when an error of the cleanup replaced it on the way out."""
        if self.signum is not None:
            raise SystemExit(128 + self.signum)

    def protect(self, directory: Path) -> None:
        """Remove ``directory`` at exit after a termination signal unless it is released first."""
        self._private.add(directory)

    def release(self, directory: Path) -> None:
        """``directory`` is gone or is meant to stay."""
        self._private.discard(directory)


# The handlers are installed for the length of ``main``'s run; ``run_one`` registers its
# runtime directory here.
TERMINATION = Termination()


class GateError(RuntimeError):
    """A harness failure: the gate could not produce a measurement."""


class TraceError(ValueError):
    """A transaction trace that is not a complete, well-formed scaling trace."""


# ---------------------------------------------------------------------------------------------
# Exact arithmetic
# ---------------------------------------------------------------------------------------------


def exact_decimal(text: str, what: str) -> Fraction:
    """A non-negative decimal (at most nine fractional digits) as an exact fraction."""
    if not isinstance(text, str) or _DECIMAL_RE.match(text) is None:
        raise ValueError(f"{what} must be a plain non-negative decimal, got {text!r}")
    return Fraction(text)


def decimal_text(value: Fraction, places: int = 9) -> str:
    """Render ``value`` (a multiple of ``10^-places``) as a canonical decimal string."""
    scaled = value * 10**places
    if scaled.denominator != 1 or scaled < 0:
        raise ValueError(f"{value} is not a non-negative multiple of 1e-{places}")
    whole, fraction = divmod(scaled.numerator, 10**places)
    if fraction == 0:
        return str(whole)
    return f"{whole}.{fraction:0{places}d}".rstrip("0")


def ns_of_seconds(text: str, what: str, unit: int = NS) -> int:
    """Exact integer nanoseconds of a decimal number of seconds (or of another ``unit``)."""
    value = exact_decimal(text, what) * unit
    if value.denominator != 1:
        raise ValueError(f"{what} must be a whole number of nanoseconds")
    return int(value)


def percentile_nearest_rank(values: Sequence[int], percent: int) -> int:
    """The nearest-rank percentile: the ``ceil(percent / 100 * n)``-th smallest value."""
    if not values or not 0 < percent <= 100:
        raise ValueError("percentile of an empty sample or outside (0, 100]")
    ordered = sorted(values)
    return ordered[(percent * len(ordered) + 99) // 100 - 1]


def p95_nearest_rank(values: Sequence[int]) -> int:
    """The nearest-rank 95th percentile, the gate's latency statistic."""
    return percentile_nearest_rank(values, 95)


def median(values: Sequence[Fraction]) -> Fraction:
    """The median; the mean of the two middle values of an even-sized sample."""
    if not values:
        raise ValueError("median of an empty sample")
    ordered = sorted(values)
    middle = len(ordered) // 2
    if len(ordered) % 2:
        return ordered[middle]
    return (ordered[middle - 1] + ordered[middle]) / 2


def fraction_json(value: Optional[Fraction]) -> Optional[dict[str, Any]]:
    """An exact rational with a rounded decimal view for readers."""
    if value is None:
        return None
    return {"exact": f"{value.numerator}/{value.denominator}", "decimal": round(float(value), 6)}


def cohort_count(duration_ns: int, rate: Fraction) -> int:
    """Scheduled requests of one cohort: ``ceil(duration * rate)`` (the collector's rule)."""
    return -(-duration_ns * rate.numerator // (NS * rate.denominator))


def submission_lag_bound_ns(rate: Fraction) -> int:
    """The largest lag the collector admits: one quarter of the arrival period, floored."""
    return (NS * rate.denominator) // (4 * rate.numerator)


# ---------------------------------------------------------------------------------------------
# Options and the evidence ledger
# ---------------------------------------------------------------------------------------------


@dataclass(frozen=True)
class Options:
    """Resolved, validated options of one gate run (everything the plan records)."""

    pairs: int
    accounts: int
    offered_load_tps: str
    warmup_s: str
    measurement_s: str
    drain_s: str
    max_submission_lag_ms: str
    resource_interval_ms: int
    resource_timeout_ms: int
    resource_max_start_lag_ms: int
    status_body_bytes: int
    metrics_body_bytes: int
    journal_bytes: int
    trace_bytes: int
    receipt_bytes: int
    manifest_bytes: int
    report_bytes: int
    min_latency_samples: int
    seed_namespace: str
    fund: str
    base_api_port: int
    base_p2p_port: int
    storage_budget_mb: int
    validator_workers: int
    preparation_lookahead: int
    preparation_concurrency: int
    preparation_ahead_ms: int
    max_submissions: int
    max_in_flight: int
    max_status_requests: int
    poll_interval_ms: int
    journal_capacity: int
    load_profile: str
    keep_state: bool = False

    @property
    def rate(self) -> Fraction:
        return exact_decimal(self.offered_load_tps, "--offered-load-tps")

    def rate_for(self, variant: str) -> Fraction:
        """Aggregate rate for this variant of the recorded experiment."""
        if self.load_profile == "fixed":
            return self.rate
        if self.load_profile == "proportional":
            return self.rate * LANES[variant]
        raise ValueError("--load-profile must be fixed or proportional")

    @property
    def warmup_ns(self) -> int:
        return ns_of_seconds(self.warmup_s, "--warmup")

    @property
    def measurement_ns(self) -> int:
        return ns_of_seconds(self.measurement_s, "--measurement")

    @property
    def drain_ns(self) -> int:
        return ns_of_seconds(self.drain_s, "--drain")

    @property
    def geometry(self) -> budget.CaptureGeometry:
        return budget.CaptureGeometry(
            VALIDATORS,
            self.resource_interval_ms * 1_000_000,
            self.measurement_ns,
            self.drain_ns,
        )


def pair_seed(namespace: str, pair: int) -> str:
    """The exact workload seed of a pair: both variants of a pair share it."""
    return hashlib.sha256(f"{namespace}:{pair}".encode()).hexdigest()


def run_order(pairs: int) -> list[tuple[int, str]]:
    """Run order: odd pairs start with ``one_lane``, even pairs with ``four_lane``."""
    order = []
    for pair in range(1, pairs + 1):
        variants = VARIANTS if pair % 2 else tuple(reversed(VARIANTS))
        order.extend((pair, variant) for variant in variants)
    return order


def validate_options(options: Options) -> None:
    """Reject a plan the collector, the probe or the evidence ledger would refuse."""
    if type(options.validator_workers) is not int or not 1 <= options.validator_workers <= 8:
        raise ValueError("invalid local validator worker count")
    if not 1 <= options.pairs <= PAIRS:
        raise ValueError(f"--pairs must be in 1..={PAIRS}")
    if options.accounts % 4 or not 4 <= options.accounts <= MAX_ACCOUNTS:
        raise ValueError("--accounts must be a multiple of four in 4..=64 (one route per lane)")
    for variant in VARIANTS:
        validate_workload(options, options.rate_for(variant))
    interval = options.resource_interval_ms
    if not (
        2 <= interval <= 60_000
        and 1 <= options.resource_timeout_ms <= interval // 2
        and 0 <= options.resource_max_start_lag_ms <= interval // 4
    ):
        raise ValueError("resource timing needs 2 <= interval <= 60000 ms, timeout <= interval/2, lag <= interval/4")
    try:
        options.geometry  # noqa: B018 - constructor validation
    except budget.BudgetError as error:
        raise ValueError(f"resource sampling geometry rejected: {error}") from None
    if not re.fullmatch(r"\d+(\.\d+)?", options.fund):
        raise ValueError("--fund must be a non-negative decimal quantity")


def validate_workload(options: Options, rate: Fraction) -> None:
    """Check the collector's exact timing and per-account bounds at one aggregate rate."""
    if rate <= 0 or rate > NS:
        raise ValueError("--offered-load-tps must be positive and at most one per nanosecond")
    warmup, measurement, drain = options.warmup_ns, options.measurement_ns, options.drain_ns
    if measurement <= 0 or not 0 < drain <= 300 * NS:
        raise ValueError("--measurement must be positive and --drain in (0, 300] seconds")
    lag_ns = ns_of_seconds(options.max_submission_lag_ms, "--max-submission-lag-ms", 1_000_000)
    if lag_ns > submission_lag_bound_ns(rate):
        raise ValueError("--max-submission-lag-ms exceeds one quarter of the arrival period")
    counts = (cohort_count(warmup, rate), cohort_count(measurement, rate))
    if counts[1] == 0 or any(count % options.accounts for count in counts):
        raise ValueError(
            f"each cohort must hold whole account rounds: {counts[0]} warmup and {counts[1]} "
            f"measurement requests over {options.accounts} accounts"
        )
    if sum(counts) > MAX_REQUESTS or sum(counts) // options.accounts > MAX_EFFECTS_PER_ACCOUNT:
        raise ValueError(
            f"{sum(counts)} requests exceed {MAX_EFFECTS_PER_ACCOUNT} effects per account; "
            "add accounts or shorten the schedule"
        )
    if counts[1] < options.min_latency_samples:
        raise ValueError(
            f"the measurement cohort ({counts[1]} requests) is below the "
            f"{options.min_latency_samples}-sample latency minimum"
        )


def worker_static_files() -> tuple[budget.StaticFile, ...]:
    """The five pinned probe-worker sources, charged at their actual sizes."""
    return tuple(
        budget.StaticFile(f"source.{name}", (NEXUS_DIR / name).stat().st_size) for name in WORKER_SOURCES
    )


def evidence_budget(options: Options, static_files: tuple[budget.StaticFile, ...]) -> budget.EvidenceBudget:
    """Admit the complete ten-run ledger (all five pairs, even for a partial run)."""
    runs = []
    for pair in range(1, PAIRS + 1):
        for variant in VARIANTS:
            prefix = f"pair{pair}.{variant}"
            runs.append(
                budget.RunBudget(
                    pair,
                    variant,
                    options.geometry,
                    budget.FileBudget(f"{prefix}.journal", options.journal_bytes),
                    budget.FileBudget(f"{prefix}.trace", options.trace_bytes),
                    budget.FileBudget(f"{prefix}.receipt", options.receipt_bytes),
                )
            )
    return budget.admit_experiment(
        policy=budget.CapturePolicy(options.status_body_bytes, options.metrics_body_bytes),
        runs=tuple(runs),
        static_files=static_files,
        manifest=budget.FileBudget("plan", options.manifest_bytes),
        report=budget.FileBudget("verdict", options.report_bytes),
        other_control=(),
    )


def write_bounded_json(path: Path, value: Any, cap: int) -> int:
    """Write ``value`` as JSON unless it exceeds its admitted allocation; never truncate."""
    raw = (json.dumps(value, indent=2, sort_keys=True) + "\n").encode()
    if len(raw) > cap:
        raise GateError(f"{path.name} is {len(raw)} bytes, above its {cap}-byte allocation")
    staging = path.with_name(f".{path.name}.{os.getpid()}.tmp")
    staging.write_bytes(raw)
    os.replace(staging, path)
    return len(raw)


# ---------------------------------------------------------------------------------------------
# Measurements
# ---------------------------------------------------------------------------------------------


@dataclass(frozen=True)
class RunMeasurement:
    """Exact measurements of one run's transaction trace."""

    pair_index: int
    variant: str
    warmup_requests: int
    measurement_requests: int
    committed_in_window: int
    drain_committed: int
    throughput_tps: Fraction
    p95_latency_ns: int
    max_latency_ns: int
    latencies_ns: tuple[int, ...]
    first_height: int
    last_height: int

    def to_json(self) -> dict[str, Any]:
        """The measurement without the raw latency sample (the trace keeps it)."""
        return {
            "warmup_requests": self.warmup_requests,
            "measurement_requests": self.measurement_requests,
            "committed_in_window": self.committed_in_window,
            "drain_committed": self.drain_committed,
            "throughput_tps": fraction_json(self.throughput_tps),
            "p50_latency_ms": round(percentile_nearest_rank(self.latencies_ns, 50) / 1e6, 3),
            "p95_latency_ms": round(self.p95_latency_ns / 1e6, 3),
            "p99_latency_ms": round(percentile_nearest_rank(self.latencies_ns, 99) / 1e6, 3),
            "max_latency_ms": round(self.max_latency_ns / 1e6, 3),
            "first_height": self.first_height,
            "last_height": self.last_height,
        }


def _int(value: Any, what: str, low: int = 0) -> int:
    if type(value) is not int or value < low:
        raise TraceError(f"{what} must be an integer >= {low}")
    return value


def measure_trace(
    trace: Mapping[str, Any],
    *,
    pair_index: int,
    variant: str,
    seed: str,
    schedule: Options,
) -> RunMeasurement:
    """Measure one run: committed-in-window throughput and offer-to-Applied latency.

    Every scheduled request must be present exactly once in its cohort order and settled; a
    trace from another pair, variant or seed, or with a missing, duplicated, reordered or
    inconsistent row, is not a measurement.
    """
    if not isinstance(trace, Mapping) or trace.get("schema") != TRACE_SCHEMA:
        raise TraceError("not a scaling transaction trace")
    if (_int(trace.get("pair_index"), "trace pair", 1), trace.get("variant"), trace.get("seed")) != (
        pair_index, variant, seed
    ):
        raise TraceError("trace belongs to another pair, variant or seed")
    rows = trace.get("transactions")
    if not isinstance(rows, list):
        raise TraceError("trace has no transaction list")
    rate, measurement_ns, drain_ns = schedule.rate_for(variant), schedule.measurement_ns, schedule.drain_ns
    warmup_start = -schedule.warmup_ns - drain_ns
    max_lag = ns_of_seconds(schedule.max_submission_lag_ms, "--max-submission-lag-ms", 1_000_000)
    expected_warmup = cohort_count(schedule.warmup_ns, rate)
    expected_measurement = cohort_count(measurement_ns, rate)
    expected = [("warmup", index) for index in range(1, expected_warmup + 1)]
    expected += [("measurement", index) for index in range(1, expected_measurement + 1)]
    if len(rows) != len(expected):
        raise TraceError(f"trace has {len(rows)} rows, the schedule has {len(expected)}")
    latencies: list[int] = []
    committed = 0
    heights: list[int] = []
    hashes: set[str] = set()
    for row, (cohort, sequence) in zip(rows, expected, strict=True):
        if (not isinstance(row, Mapping) or row.get("cohort") != cohort
                or _int(row.get("sequence"), "trace sequence", 1) != sequence):
            raise TraceError(f"trace row out of schedule order at {cohort} {sequence}")
        logical_id = hashlib.sha256(f"{seed}:{cohort}:{sequence}".encode()).hexdigest()
        if row.get("logical_id") != logical_id:
            raise TraceError("trace changes the scheduled logical transaction")
        transaction_hash = row.get("hash")
        if not isinstance(transaction_hash, str) or not transaction_hash or transaction_hash in hashes:
            raise TraceError("trace repeats or omits a transaction hash")
        hashes.add(transaction_hash)
        offer = _int(row.get("offer_offset_ns"), "offer_offset_ns", -(1 << 62))
        scheduled = _int(row.get("scheduled_offset_ns"), "scheduled_offset_ns", -(1 << 62))
        # Match Schedule::plan in iroha_cli/src/transaction_load.rs. Round each absolute
        # offset down, since repeated addition of a rounded period would drift.
        offset = (sequence - 1) * NS * rate.denominator // rate.numerator
        if scheduled != offset + (warmup_start if cohort == "warmup" else 0):
            raise TraceError(f"scheduled offset differs from the plan at {cohort} {sequence}")
        if (not 0 <= offer - scheduled <= max_lag
                or _int(row.get("submission_lag_ns"), "submission lag") != offer - scheduled):
            raise TraceError("trace exceeds or misstates its submission lag")
        acknowledgment = row.get("acknowledgment")
        applied = row.get("applied")
        if not isinstance(acknowledgment, Mapping) or not isinstance(applied, Mapping):
            raise TraceError("trace row has no acknowledgment or applied observation")
        if (applied.get("status"), applied.get("scope"), applied.get("resolved_from")) != ("Applied", "global", "state"):
            raise TraceError("trace row is not a global state-resolved Applied observation")
        if (acknowledgment.get("status") != "Accepted" or acknowledgment.get("hash") != transaction_hash
                or acknowledgment.get("rejection") is not None or applied.get("hash") != transaction_hash):
            raise TraceError("trace row does not bind its accepted transaction")
        applied_ns = _int(applied.get("offset_ns"), "applied offset", -(1 << 62))
        height = _int(applied.get("block_height"), "block_height", 1)
        ack_ns = _int(acknowledgment.get("offset_ns"), "acknowledgment offset", -(1 << 62))
        if ack_ns < offer or applied_ns <= offer:
            raise TraceError("trace row acknowledges or applies before its offer")
        last = -1 if cohort == "warmup" else measurement_ns + drain_ns
        if max(applied_ns, ack_ns) > last:
            raise TraceError("trace row completed after its drain deadline")
        if cohort == "measurement":
            latencies.append(applied_ns - offer)
            heights.append(height)
            if applied_ns < measurement_ns:
                committed += 1
    throughput = Fraction(committed * NS, measurement_ns)
    return RunMeasurement(
        pair_index=pair_index,
        variant=variant,
        warmup_requests=expected_warmup,
        measurement_requests=expected_measurement,
        committed_in_window=committed,
        drain_committed=expected_measurement - committed,
        throughput_tps=throughput,
        p95_latency_ns=p95_nearest_rank(latencies),
        max_latency_ns=max(latencies),
        latencies_ns=tuple(latencies),
        first_height=min(heights),
        last_height=max(heights),
    )


def capture_manifests(capture_dir: Path) -> list[dict[str, Any]]:
    """Every published capture manifest of a run, preflight first, samples in order."""
    manifests = []
    for path in sorted(capture_dir.glob("*.json")):
        if re.fullmatch(r"(preflight|sample)-[0-9]{10}\.json", path.name) is None:
            continue
        manifests.append(json.loads(path.read_text()))
    manifests.sort(key=lambda value: (value.get("kind") != "preflight", value.get("sequence", 0)))
    return manifests


def _capture_identities(peers: list[Any], executable_sha256: str) -> tuple[dict[str, Any], ...]:
    """Recover the four kernel lifetimes bracketed by the probe in peer order."""
    bounds = {
        "pid": (2, 2**31), "uid": (0, 2**32), "start_seconds": (1, 2**64),
        "start_microseconds": (0, 1_000_000), "start_abstime": (1, 2**64),
    }
    identities = []
    for index, peer in enumerate(peers):
        if not isinstance(peer, dict) or peer.get("peer_id") != f"peer{index}":
            raise TraceError("resource capture changed validator order")
        for key in ("process_before", "process_after"):
            sample = peer.get(key)
            identity = sample.get("identity") if isinstance(sample, dict) else None
            if (not isinstance(identity, dict) or set(identity) != bounds.keys() | {"image_uuid", "executable_sha256"}
                    or any(type(identity[k]) is not int or not low <= identity[k] < high
                           for k, (low, high) in bounds.items())
                    or not isinstance(identity["image_uuid"], str)
                    or not re.fullmatch(r"[0-9a-f]{32}", identity["image_uuid"]) or identity["image_uuid"] == "0" * 32
                    or identity["executable_sha256"] != executable_sha256):
                raise TraceError(f"invalid validator lifetime or executable for peer{index}")
        if peer["process_before"]["identity"] != peer["process_after"]["identity"]:
            raise TraceError(f"validator changed during capture for peer{index}")
        identities.append(peer["process_before"]["identity"])
    if len({identity["pid"] for identity in identities}) != VALIDATORS:
        raise TraceError("resource capture requires four distinct validator processes")
    return tuple(identities)


def _resource_end(request: Mapping[str, Any], response: Mapping[str, Any], sampling: Mapping[str, int],
                  previous_end: int) -> int:
    """Replay the Rust collector's monotonic brackets, including its strict endpoint deadline."""
    start = _int(request.get("start_offset_ns"), "resource request start", previous_end)
    if _int(response.get("start_offset_ns"), "resource observation start") != start:
        raise TraceError("resource observation changed its request start")
    end = _int(response.get("end_offset_ns"), "resource end", start)
    origin = start
    if request["kind"] == "sample":
        scheduled = (request["sequence"] - 1) * sampling["interval_ns"]
        if (any(_int(row.get("scheduled_offset_ns"), "resource schedule") != scheduled for row in (request, response))
                or not scheduled <= start <= scheduled + sampling["max_start_lag_ns"]):
            raise TraceError("resource sample missed its fixed schedule")
        if scheduled == sampling["final_offset_ns"]:
            origin = scheduled  # Start lag cannot extend the endpoint at measurement + drain.
    if end >= origin + sampling["response_deadline_ns"]:
        raise TraceError("resource response exceeded collector clock deadline")
    return end


def _matches_fields(record: Any, expected: Mapping[str, Any]) -> bool:
    """Compare required journal fields without treating booleans or floats as integers."""
    return isinstance(record, dict) and all(
        key in record and type(record[key]) is type(value) and record[key] == value
        for key, value in expected.items()
    )


def _verify_final_request(
    final: Mapping[str, Any], row: Mapping[str, Any], options: Options, account_offset: int
) -> None:
    """Bind a collector Record to its validated trace and the peer-local StateApplied observation."""
    plan = {key: row[key] for key in ("cohort", "sequence", "logical_id", "scheduled_offset_ns")}
    plan["account_index"] = (account_offset + row["sequence"] - 1) % options.accounts
    if not _matches_fields(final.get("plan"), plan):
        raise TraceError("final request differs from the scheduled account or input")
    if not _matches_fields(final, {
        "hash": row["hash"], "offer_offset_ns": row["offer_offset_ns"],
        "acknowledgment_offset_ns": row["acknowledgment"]["offset_ns"],
        "applied_offset_ns": row["applied"]["offset_ns"], "block_height": row["applied"]["block_height"],
        "local_block_height": row["applied"]["block_height"], "submission_finished": True, "failure": None,
    }):
        raise TraceError("final request differs from the accepted transaction or applied height")
    _int(final.get("status_attempts"), "global status attempts", 1)
    _int(final.get("local_status_attempts"), "local status attempts", 1)
    local = _int(final.get("local_applied_offset_ns"), "local applied offset", -(1 << 62))
    last = -1 if row["cohort"] == "warmup" else options.measurement_ns + options.drain_ns
    if not row["offer_offset_ns"] < local <= last:
        raise TraceError("local application outside the original offer and drain window")


def verified_captures(
    directory: Path, options: Options, pair: int, variant: str, seed: str, executable_sha256: str,
    transactions: Sequence[Mapping[str, Any]],
) -> tuple[tuple[str, ...], list[dict[str, Any]]]:
    """Follow the receipted journal to the authorities, each captured body and the final settlements."""
    captures = directory / "captures"

    def verified_file(reference: Any, name: str, limit: int) -> bytes:
        path = captures / name
        if (not isinstance(reference, dict) or reference.get("name") != name
                or not 0 < path.stat().st_size <= limit):
            raise TraceError(f"invalid capture reference for {name}")
        data = path.read_bytes()
        if (reference.get("bytes") != len(data) or reference.get("sha256") != hashlib.sha256(data).hexdigest()):
            raise TraceError(f"capture {name} differs from its journal evidence")
        return data

    if not isinstance(executable_sha256, str) or not _HEX64_RE.fullmatch(executable_sha256):
        raise TraceError("plan has no pinned validator executable digest")
    geometry = options.geometry
    sampling = {
        "interval_ns": geometry.interval_ns, "response_deadline_ns": options.resource_timeout_ms * 1_000_000,
        "max_start_lag_ns": options.resource_max_start_lag_ms * 1_000_000, "first_offset_ns": 0,
        "final_offset_ns": geometry.final_offset_ns, "sample_count": geometry.sample_count,
    }
    pending = None
    previous_end = 0
    original = None
    manifests = []
    finished = False
    with (directory / "journal.jsonl").open("rb") as journal:
        plan = json.loads(journal.readline())
        expected = {
            "event": "plan", "schema": JOURNAL_SCHEMA, "pair_index": pair, "variant": variant,
            "seed": seed, "workload": "self_owned_account_metadata_insert_v1",
            "account_selection": ACCOUNT_SELECTION, "max_effects_per_account": MAX_EFFECTS_PER_ACCOUNT,
            "warmup_ns": options.warmup_ns, "measurement_ns": options.measurement_ns, "drain_ns": options.drain_ns,
            # Poll resolution and concurrency affect observed commit latency. A valid
            # receipt alone cannot establish that both collectors used the same bounds.
            "submission_lag_bound_ns": ns_of_seconds(
                options.max_submission_lag_ms, "--max-submission-lag-ms", 1_000_000
            ),
            "preparation_lookahead": options.preparation_lookahead,
            "preparation_concurrency": options.preparation_concurrency,
            "preparation_ahead_ns": options.preparation_ahead_ms * 1_000_000,
            "max_submissions": options.max_submissions,
            "max_in_flight": options.max_in_flight,
            "max_status_requests": options.max_status_requests,
            "poll_interval_ns": options.poll_interval_ms * 1_000_000,
            "scheduled_requests": sum(
                cohort_count(ns, options.rate_for(variant)) for ns in (options.warmup_ns, options.measurement_ns)
            ),
        }
        if not _matches_fields(plan, expected) or plan.get("local_applied_required") is not True:
            raise TraceError("collector plan differs from the matched workload")
        accounts = plan.get("accounts")
        if (not isinstance(accounts, list) or len(accounts) != options.accounts
                or any(not isinstance(row, dict) or not isinstance(row.get("authority"), str)
                       or not row["authority"] for row in accounts)):
            raise TraceError("collector account pool is incomplete")
        authorities = tuple(row["authority"] for row in accounts)
        if len(set(authorities)) != len(authorities):
            raise TraceError("collector repeats a signing authority")
        selector = hashlib.sha256(f"scaling-account-offset-v1:{seed}".encode()).digest()
        account_offset = int.from_bytes(selector[:8], "little") % options.accounts
        finalized = 0
        closed = False
        for line in journal:
            last = json.loads(line)
            event = last.get("event") if isinstance(last, dict) else None
            if closed:
                raise TraceError("unexpected journal row after collection finished")
            if event == "request_final":
                if not finished or finalized >= len(transactions):
                    raise TraceError("unexpected final request")
                _verify_final_request(last, transactions[finalized], options, account_offset)
                finalized += 1
                continue
            if event == "collection_finished":
                if (not finished or finalized != len(transactions)
                        or not _matches_fields(last, {"passed": True, "failure": None})):
                    raise TraceError("collector did not settle every request through drain")
                closed = True
                continue
            if not isinstance(event, str) or not event.startswith("resource_"):
                continue
            sequence = len(manifests)
            closing = sequence == geometry.captures_per_run
            if finished or _int(last.get("sequence"), "resource sequence") != sequence:
                raise TraceError("resource collection out of sequence")
            if event == "resource_request":
                if not sequence or pending is not None or last.get("kind") != ("finish" if closing else "sample"):
                    raise TraceError("unexpected resource request")
                pending = last
                continue
            if not sequence or closing:
                if last.get("sampling") != sampling or any(type(v) is not int for v in last["sampling"].values()):
                    raise TraceError("resource sampling parameters differ from plan")
            if sequence:
                if pending is None or event != ("resource_collection_finished" if closing else "resource_observation"):
                    raise TraceError("resource response missing its request")
                previous_end = _resource_end(pending, last, sampling, previous_end)
                pending = None
                if closing:
                    finished = True
                    continue
            if (not sequence and event != "resource_preflight") or last.get("outcome") != "complete":
                raise TraceError("incomplete or out-of-order resource observation")
            kind = "sample" if sequence else "preflight"
            prefix = f"{kind}-{sequence:010}"
            manifest = json.loads(verified_file(last.get("manifest"), f"{prefix}.json", budget.CAPTURE_MANIFEST_BYTES))
            if (not isinstance(manifest, dict) or manifest.get("kind") != kind
                    or _int(manifest.get("sequence"), "manifest sequence") != sequence
                    or not isinstance(manifest.get("peers"), list) or len(manifest["peers"]) != VALIDATORS):
                raise TraceError("resource manifest differs from its scheduled capture")
            identities = _capture_identities(manifest["peers"], executable_sha256)
            if original is None:
                original = identities
            elif identities != original:
                raise TraceError("resource sample changed a preflight validator lifetime")
            for index, peer in enumerate(manifest["peers"]):
                for role, cap in (("status", options.status_body_bytes), ("metrics", options.metrics_body_bytes)):
                    if not isinstance(peer.get(role), dict):
                        raise TraceError(f"missing {role} capture for peer{index}")
                    verified_file(peer[role].get("body"), f"{prefix}-peer-{index:04}-{role}.body", cap)
            manifests.append(manifest)
        if not closed:
            raise TraceError("collector did not finish through drain")
    return authorities, manifests


def resource_maxima(manifests: Sequence[Mapping[str, Any]], expected_samples: int) -> dict[str, Any]:
    """Resource maxima of a run through drain, and whether the capture series is complete.

    Complete means the preflight and every scheduled sample (measurement start through the
    end of the drain) were published and available (every validator's process, ``/status``
    queue and Kura inventory observed).
    """
    samples = [value for value in manifests if value.get("kind") == "sample"]
    preflight = [value for value in manifests if value.get("kind") == "preflight"]
    sequences = [value.get("sequence") for value in samples]
    complete = (
        len(preflight) == 1 and preflight[0].get("sequence") == 0
        and len(manifests) == expected_samples + 1
        and sequences == list(range(1, expected_samples + 1))
        and all(value.get("schema") == CAPTURE_SCHEMA and value.get("available") is True for value in manifests)
    )
    maxima: dict[str, Optional[int]] = {
        "rss_bytes_sum": None,
        "rss_bytes_peer": None,
        "queue_size_sum": None,
        "queue_size_peer": None,
        "kura_storage_bytes_sum": None,
        "kura_represented_entries_sum": None,
    }

    def raise_to(key: str, value: Any) -> None:
        nonlocal complete
        if type(value) is not int or value < 0:
            complete = False
        elif maxima[key] is None or value > maxima[key]:
            maxima[key] = value

    for value in manifests:
        aggregates = value.get("aggregates") or {}
        raise_to("rss_bytes_sum", aggregates.get("rss_before_bytes"))
        raise_to("rss_bytes_sum", aggregates.get("rss_after_bytes"))
        raise_to("queue_size_sum", aggregates.get("queue_size_sum"))
        raise_to("queue_size_peer", aggregates.get("queue_size_max"))
        inventory = aggregates.get("inventory") or {}
        raise_to("kura_storage_bytes_sum", inventory.get("storage_bytes"))
        raise_to("kura_represented_entries_sum", inventory.get("represented_entries"))
        peers = value.get("peers") or []
        if [peer.get("peer_id") for peer in peers] != [f"peer{index}" for index in range(VALIDATORS)]:
            complete = False
        for peer in peers:
            for sample in ("process_before", "process_after"):
                raise_to("rss_bytes_peer", (peer.get(sample) or {}).get("rss_bytes"))
    return {"complete": complete, "captures": len(manifests), "expected_samples": expected_samples, "maxima": maxima}


def node_counter_window(
    capture_dir: Path, manifests: Sequence[Mapping[str, Any]], window_samples: tuple[int, int]
) -> Optional[dict[str, Any]]:
    """Nodes' own committed-transaction counters across the measurement window.

    ``txs_approved`` of each validator's ``/status`` in the captures at the start (sample 1,
    offset 0) and end (the sample at the end of the measurement window) of the window.
    """
    by_sequence = {value.get("sequence"): value for value in manifests if value.get("kind") == "sample"}
    first, last = (by_sequence.get(sequence) for sequence in window_samples)
    if first is None or last is None:
        return None
    peers = []
    for start, end in zip(first.get("peers") or [], last.get("peers") or [], strict=False):
        values = []
        for peer in (start, end):
            body = ((peer.get("status") or {}).get("body") or {}).get("name")
            status = json.loads((capture_dir / body).read_text()) if body else {}
            values.append((status.get("txs_approved"), status.get("blocks")))
        (tx_start, block_start), (tx_end, block_end) = values
        if not all(type(item) is int for item in (tx_start, tx_end, block_start, block_end)):
            return None
        peers.append(
            {
                "peer": start.get("peer_id"),
                "txs_approved": tx_end - tx_start,
                "blocks": block_end - block_start,
            }
        )
    if not peers:
        return None
    return {"window_samples": list(window_samples), "peers": peers}


def metric_value(body: str, name: str) -> Optional[int]:
    """The integer value of the unlabeled Prometheus sample ``name`` in a ``/metrics`` body."""
    values = []
    for line in body.splitlines():
        fields = line.split()
        if len(fields) >= 2 and fields[0] == name:
            try:
                value = Fraction(fields[1])
            except (ValueError, ZeroDivisionError):
                return None
            if value.denominator != 1 or value < 0:
                return None
            values.append(int(value))
    return values[0] if len(values) == 1 else None


def preflight_input_slots(capture_dir: Path, manifests: Sequence[Mapping[str, Any]]) -> Optional[int]:
    """The block input slots every validator's preflight ``/metrics`` capture reports.

    ``None`` unless the preflight capture exists and every validator reports the same value.
    """
    preflight = [value for value in manifests if value.get("kind") == "preflight"]
    if len(preflight) != 1:
        return None
    values = set()
    peers = preflight[0].get("peers") or []
    for peer in peers:
        body = ((peer.get("metrics") or {}).get("body") or {}).get("name")
        if not body or not (capture_dir / body).is_file():
            return None
        values.add(metric_value((capture_dir / body).read_text(errors="replace"), INPUT_SLOTS_METRIC))
    if len(values) != 1 or not peers:
        return None
    (value,) = values
    return value


def global_ceiling(input_slots: Any, block_cadence_ms: Any) -> Optional[Fraction]:
    """The global chain's ceiling in transactions per second (``specs/sumeragi_lanes.md`` §0)."""
    if type(input_slots) is not int or type(block_cadence_ms) is not int:
        return None
    if input_slots <= 0 or block_cadence_ms <= 0:
        return None
    return Fraction(input_slots * 1000, block_cadence_ms)


def committed_blocks(before: Mapping[str, Any], after: Mapping[str, Any]) -> Optional[int]:
    """Global blocks every validator committed between two ``/v1/sumeragi/status`` snapshots."""
    def lowest(statuses: Mapping[str, Any]) -> Optional[int]:
        heights = [
            status.get("committed_height")
            for status in statuses.values()
            if isinstance(status, Mapping) and type(status.get("committed_height")) is int
        ]
        return min(heights) if len(heights) == len(statuses) and heights else None

    start, end = lowest(before), lowest(after)
    return None if start is None or end is None else end - start


def lane_frontiers(lanes_by_peer: Mapping[str, Any]) -> dict[str, dict[str, Any]]:
    """Per lane: the lowest merged height and total rescued count over validators, halts."""
    frontier: dict[str, dict[str, Any]] = {}
    for peer, statuses in lanes_by_peer.items():
        if not isinstance(statuses, list):
            continue
        for status in statuses:
            record = status.get("record") or {}
            lane = str(record.get("lane"))
            merged = (record.get("merged") or {}).get("height")
            instance = status.get("instance")
            entry = frontier.setdefault(lane, {"merged_height": None, "rescued": 0, "halted": [], "peers": []})
            if type(merged) is int and (entry["merged_height"] is None or merged < entry["merged_height"]):
                entry["merged_height"] = merged
            if type(record.get("rescued")) is int:
                entry["rescued"] += record["rescued"]
            if instance is None or instance.get("halted") is not None:
                entry["halted"].append(peer)
            entry["peers"].append(peer)
    return frontier


def lanes_used(
    variant: str,
    before: Mapping[str, Any],
    after: Mapping[str, Any],
    applied_blocks: Mapping[str, int],
) -> tuple[bool, list[str]]:
    """Whether the run used exactly its lanes: every fixed lane merged new blocks everywhere.

    ``applied_blocks`` counts, per lane, the lane-instance blocks the validators' audit logs
    applied while the load ran. A one-lane run has no lane records.
    """
    problems = []
    expected = [str(lane) for lane in range(1, LANES[variant])]
    if not all(lane_instances_running(snapshot, LANES[variant]) for snapshot in (before, after)):
        return False, [f"lane records differ from the expected {expected} on four validators or an instance halted"]
    # A minimum over the cluster can advance while a faster peer is stalled.
    # Compare each original peer's own incarnation and frontier, independently.
    for peer, statuses in before.items():
        starts = {str(status["record"]["lane"]): status for status in statuses}
        for status in after[peer]:
            lane = str(status["record"]["lane"])
            original = starts[lane]
            start = (original["record"].get("merged") or {}).get("height")
            end = (status["record"].get("merged") or {}).get("height")
            instance = original["instance"].get("instance")
            if (instance != status["instance"].get("instance")
                    or original["instance"]["signer"] != status["instance"]["signer"]
                    or original["record"]["committee"] != status["record"]["committee"]
                    or original["record"]["incarnation"] != status["record"]["incarnation"]):
                problems.append(f"lane {lane} changed instance on {peer}")
            if not (type(start) is int and type(end) is int and end > start >= 0):
                problems.append(f"lane {lane} merged no new block on {peer} ({start} -> {end})")
    for lane in expected:
        if applied_blocks.get(lane, 0) <= 0:
            problems.append(f"no validator logged an applied block of lane {lane}")
    return not problems, problems


def merge_maxima(values: Iterable[Mapping[str, Any]]) -> dict[str, Optional[int]]:
    """Element-wise maxima of several runs' resource maxima (``None`` where never observed)."""
    merged: dict[str, Optional[int]] = {}
    for maxima in values:
        for name, value in maxima.items():
            current = merged.setdefault(name, None)
            if type(value) is int and (current is None or value > current):
                merged[name] = value
    return merged


def run_failures(
    runs: Sequence[Mapping[str, Any]],
    measurements: Mapping[tuple[int, str], RunMeasurement],
    pairs: int,
    min_latency_samples: int,
) -> list[str]:
    """Why the runs do not form a complete experiment of ``pairs`` pairs (empty: complete)."""
    failures: list[str] = []
    for run in runs:
        key = (run.get("pair_index"), run.get("variant"))
        label = f"pair {key[0]} {key[1]}"
        if run.get("status") != "complete":
            failures.append(f"{label}: {run.get('failure') or 'did not complete'}")
            continue
        measurement = measurements.get(key)
        if measurement is None:
            failures.append(f"{label}: no trace measurement")
            continue
        if measurement.measurement_requests < min_latency_samples:
            failures.append(
                f"{label}: {measurement.measurement_requests} latency samples, below the minimum {min_latency_samples}"
            )
        if not (run.get("resources") or {}).get("complete"):
            failures.append(f"{label}: resource captures incomplete through drain")
        lanes = run.get("lanes") or {}
        if not lanes.get("used"):
            failures.append(f"{label}: " + "; ".join(lanes.get("problems") or ["lane usage not established"]))
    expected = {(pair, variant) for pair in range(1, pairs + 1) for variant in VARIANTS}
    present = {(run.get("pair_index"), run.get("variant")) for run in runs}
    failures.extend(f"pair {pair} {variant}: not run" for pair, variant in sorted(expected - present))
    return failures


def evaluate(
    runs: Sequence[Mapping[str, Any]],
    measurements: Mapping[tuple[int, str], RunMeasurement],
    pairs: int,
    min_latency_samples: int,
    offered_load_tps: Optional[Fraction] = None,
    *,
    load_profile: str = "fixed",
) -> dict[str, Any]:
    """The verdict of the finished runs (pure: records in, verdict out).

    The ratios need a measurement of every run of both variants. The ceiling criterion needs
    one global ceiling reported by every run (``global_ceiling``), an offered rate of at least
    that ceiling, and each variant's median within ``CEILING_TOLERANCE`` of it. The verdict
    holds for fixed load when the runs are complete and every F13 criterion holds.
    Proportional runs report measurements and require a common ceiling. They never qualify F13.
    """
    if load_profile not in ("fixed", "proportional"):
        raise ValueError("invalid load profile")
    fixed = load_profile == "fixed"
    failures = run_failures(runs, measurements, pairs, min_latency_samples)
    complete = not failures
    ceilings = {
        global_ceiling(*((run.get("global_ceiling") or {}).get(key) for key in ("input_slots", "block_cadence_ms")))
        for run in runs
    }
    ceiling = next(iter(ceilings)) if len(ceilings) == 1 else None
    if ceiling is None:
        disagree = len(ceilings) > 1 and None not in ceilings
        failures.append("runs report different global ceilings" if disagree else "global ceiling not observed in every run")
    elif offered_load_tps is None or (fixed and offered_load_tps < ceiling):
        failures.append(
            f"offered load {offered_load_tps} tx/s does not reach the global ceiling {float(ceiling):.3f} tx/s"
        )
    per_variant: dict[str, dict[str, Any]] = {}
    for variant in VARIANTS:
        rows = [measurements[(pair, variant)] for pair in range(1, pairs + 1) if (pair, variant) in measurements]
        variant_rate = offered_load_tps
        if not fixed and variant_rate is not None:
            variant_rate *= LANES[variant]
        summary: dict[str, Any] = {"runs": len(rows), "offered_load_tps": fraction_json(variant_rate)}
        if len(rows) == pairs:
            summary["median_throughput_tps"] = median([row.throughput_tps for row in rows])
            summary["pooled_p95_latency_ns"] = p95_nearest_rank([value for row in rows for value in row.latencies_ns])
            summary["resource_maxima"] = merge_maxima(
                (run.get("resources") or {}).get("maxima") or {} for run in runs if run.get("variant") == variant
            )
        per_variant[variant] = summary
    one, four = per_variant["one_lane"], per_variant["four_lane"]
    throughput_ratio = latency_ratio = None
    if "median_throughput_tps" in one and "median_throughput_tps" in four:
        if one["median_throughput_tps"] > 0:
            throughput_ratio = four["median_throughput_tps"] / one["median_throughput_tps"]
        latency_ratio = Fraction(four["pooled_p95_latency_ns"], one["pooled_p95_latency_ns"])
    throughput_ok = throughput_ratio is not None and throughput_ratio >= MIN_THROUGHPUT_RATIO
    latency_ok = latency_ratio is not None and latency_ratio <= MAX_P95_LATENCY_RATIO
    ceiling_ok = ceiling is not None and offered_load_tps is not None and (not fixed or offered_load_tps >= ceiling)
    if fixed:
        for variant in VARIANTS:
            median_tps = per_variant[variant].get("median_throughput_tps")
            if ceiling is None or median_tps is None:
                ceiling_ok = False
                continue
            if abs(median_tps - ceiling) > ceiling * CEILING_TOLERANCE:
                ceiling_ok = False
                failures.append(
                    f"{variant} median throughput {float(median_tps):.3f} tx/s is not within "
                    f"{CEILING_TOLERANCE} of the global ceiling {float(ceiling):.3f} tx/s"
                )
    if fixed and throughput_ratio is not None and not throughput_ok:
        failures.append(
            f"throughput ratio {float(throughput_ratio):.3f} is below {MIN_THROUGHPUT_RATIO} "
            "(four-lane median / one-lane median)"
        )
    if fixed and latency_ratio is not None and not latency_ok:
        failures.append(
            f"p95 latency ratio {float(latency_ratio):.3f} is above {MAX_P95_LATENCY_RATIO} "
            "(four-lane pooled p95 / one-lane pooled p95)"
        )
    ok = complete and ceiling_ok and (not fixed or (throughput_ok and latency_ok))

    def variant_json(values: Mapping[str, Any]) -> dict[str, Any]:
        result: dict[str, Any] = {"runs": values["runs"], "offered_load_tps": values["offered_load_tps"]}
        if "median_throughput_tps" in values:
            result["median_throughput_tps"] = fraction_json(values["median_throughput_tps"])
            result["pooled_p95_latency_ms"] = round(values["pooled_p95_latency_ns"] / 1e6, 3)
            result["resource_maxima"] = values["resource_maxima"]
        return result

    def run_json(run: Mapping[str, Any]) -> dict[str, Any]:
        key = (run.get("pair_index"), run.get("variant"))
        return {
            "pair_index": key[0],
            "variant": key[1],
            "status": run.get("status"),
            "failure": run.get("failure"),
            "measurement": measurements[key].to_json() if key in measurements else None,
            "node_counters": run.get("node_counters"),
            "global_blocks_committed": run.get("global_blocks_committed"),
            "global_ceiling": run.get("global_ceiling"),
            "lanes": run.get("lanes"),
            "resources": run.get("resources"),
        }

    return {
        "schema": VERDICT_SCHEMA,
        "ok": ok,
        "load_profile": load_profile,
        "release_qualifying": fixed and ok and pairs == PAIRS and min_latency_samples >= MIN_LATENCY_SAMPLES,
        "pairs": pairs,
        "thresholds": thresholds(load_profile, min_latency_samples),
        "global_ceiling_tps": fraction_json(ceiling),
        "offered_load_tps": fraction_json(offered_load_tps) if fixed else None,
        "throughput_ratio": fraction_json(throughput_ratio),
        "p95_latency_ratio": fraction_json(latency_ratio),
        "criteria": {
            "runs_complete": complete,
            "ceiling": ceiling_ok,
            **({"throughput": throughput_ok, "latency": latency_ok} if fixed else {}),
        },
        "one_lane": variant_json(one),
        "four_lane": variant_json(four),
        "runs": [run_json(run) for run in sorted(runs, key=lambda item: (item.get("pair_index", 0), item.get("variant", "")))],
        "failures": failures,
    }


# ---------------------------------------------------------------------------------------------
# Lane policy
# ---------------------------------------------------------------------------------------------


def lane_of_account(index: int, lanes: int) -> int:
    """Account ``index`` routes to lane ``index mod lanes`` (lane 0 is the default route)."""
    return index % lanes


def lane_policy(
    lane_params: Mapping[str, Any],
    da_layout: Mapping[str, Any],
    members: Sequence[Mapping[str, str]],
    account_ids: Sequence[str],
    lanes: int,
) -> dict[str, Any]:
    """The ``SumeragiLanePolicy`` of a ``lanes``-lane run (``lanes - 1`` fixed lanes).

    Every fixed lane pins the whole validator set (``members``: BLS-normal ``peer`` keys with
    base64 ``pop``) in dataspace 0; explicit account routes send each load account to its lane
    (accounts of lane 0 need no route). The bounds are those ``for_chain`` gives a chain's
    first policy; ``lane_params`` are the chain's own consensus parameters.
    """
    if lanes < 2 or len(account_ids) % lanes:
        raise ValueError("a lane policy needs at least two lanes and whole account rounds")
    if len(members) != VALIDATORS or len({member["peer"] for member in members}) != VALIDATORS:
        raise ValueError("a fixed lane needs all four distinct validators")
    # Author canonical PeerId order before signing. Every member is BLS-normal,
    # so its canonical multihash has the same prefix and fixed-width hex payload.
    committee = sorted(
        ({"peer": member["peer"], "pop": member["pop"]} for member in members),
        key=lambda member: member["peer"],
    )
    return {
        "da_layout": dict(da_layout),
        "anchor_freshness": LANE_ANCHOR_FRESHNESS,
        "max_merge_blocks": LANE_MAX_MERGE_BLOCKS,
        "stall_window": LANE_STALL_WINDOW,
        "lane_params": dict(lane_params),
        "fixed": [
            {"lane": lane, "dataspace": LANE_DATASPACE, "committee": committee} for lane in range(1, lanes)
        ],
        "routes": [
            {"lane": lane_of_account(index, lanes), "account": account, "instruction": None}
            for index, account in enumerate(account_ids)
            if lane_of_account(index, lanes) != 0
        ],
        "autoscale": None,
    }


def lane_policy_parameter(policy: Mapping[str, Any]) -> dict[str, Any]:
    """The ``SetParameter`` payload (``Parameter::Custom``) that installs ``policy``."""
    return {"Custom": {"id": LANE_POLICY_PARAMETER, "payload": policy}}


# ---------------------------------------------------------------------------------------------
# Harness: network, accounts, lanes, load
# ---------------------------------------------------------------------------------------------


def sha256_file(path: Path) -> str:
    """SHA-256 of a file's contents."""
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def pin_executable(source: Path, target: Path) -> str:
    """Copy ``source`` to a private single-link executable; return its SHA-256.

    The probe admits only an owned, single-link executable image (Cargo hard-links its
    outputs), and pins the running validators to its exact path and digest.
    """
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, target)
    os.chmod(target, 0o755)
    return sha256_file(target)


def write_private(path: Path, text: str) -> None:
    """Write an owner-only (0600) file atomically."""
    path.parent.mkdir(parents=True, exist_ok=True)
    staging = path.with_name(f".{path.name}.{os.getpid()}.tmp")
    descriptor = os.open(staging, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(descriptor, "w") as handle:
        handle.write(text)
    os.replace(staging, path)


def toml_value(text: str, section: Optional[str], key: str) -> Optional[str]:
    """A basic-string value of ``key`` at the top level (``section=None``) or in ``[section]``."""
    if section is not None:
        return soak.toml_string_value(text, section, key)
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("["):
            return None
        match = re.match(rf'^{re.escape(key)}\s*=\s*"((?:[^"\\]|\\.)*)"', stripped)
        if match:
            return json.loads(f'"{match.group(1)}"')
    return None


_ACCOUNT_NETWORK_RE = re.compile(r'^(profile\s*=\s*"[^"\\]*"|chain_discriminant\s*=\s*[0-9]+)\s*(#.*)?$')


def account_network_context(text: str) -> str:
    """The verbatim ``profile``/``chain_discriminant`` assignments of ``[account]`` in ``text``.

    Client configs state their network context explicitly (there is no default network), so
    accounts generated from a base config inherit exactly the localnet client's context.
    """
    current = None
    found = []
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("["):
            current = stripped
            continue
        match = _ACCOUNT_NETWORK_RE.match(stripped) if current == "[account]" else None
        if match:
            found.append(match.group(1))
    if not found:
        raise GateError("the localnet client config states no [account] network context")
    return "".join(f"{assignment}\n" for assignment in found)


class GateNetwork(soak.Localnet):
    """A soak localnet (fresh four-validator ``kagami localnet``) with gate helpers."""

    def configure_validators(self, options: Options) -> None:
        """Share host workers across the committee and bind the probed loopback endpoints."""
        super().patch_configs(None, options.storage_budget_mb * MIB)
        workers = str(options.validator_workers)
        # Bind after generation so Kagami keeps the normal handshake puzzle parameters.
        for index in range(self.validators):
            path = self.config(index)
            text = path.read_text()
            text = soak.set_toml_keys(text, "concurrency", {
                "scheduler_min_threads": workers,
                "scheduler_max_threads": workers,
                "rayon_global_threads": workers,
            })
            text = soak.set_toml_keys(text, "pipeline", {"workers": workers})
            for section, port in (("network", self.p2p_port(index)), ("torii", self.api_port(index))):
                address = soak.toml_string(soak.addr_literal("127.0.0.1", port))
                text = soak.set_toml_keys(text, section, {"address": address})
            path.write_text(text)

    def cli(self, config: Path, arguments: list[str], timeout: float = 120.0, stdin: Optional[str] = None) -> str:
        """Run ``iroha --config <config> <arguments>``; its stdout, or a GateError."""
        result = subprocess.run(
            [str(self.bins["iroha"]), "--config", str(config), *arguments],
            input=stdin,
            capture_output=True,
            text=True,
            check=False,
            timeout=timeout,
        )
        if result.returncode != 0:
            # Config parsing errors can echo signing inputs. Only report the operation
            # and exit status from helper processes to the persistent evidence.
            raise GateError(f"iroha {arguments[0]} failed ({result.returncode})")
        return result.stdout

    def funder_config(self) -> Path:
        """An owner-only client config signing with the genesis key (it minted the fee asset)."""
        path = self.run_dir / "clients" / "funder.toml"
        if not path.exists():
            text = self.client_config(0).read_text()
            for key, source in (("public_key", "genesis.public_key"), ("private_key", "genesis.private_key")):
                value = (self.net_dir / source).read_text().strip()
                text = soak.set_toml_keys(text, "account", {key: soak.toml_string(value)})
            write_private(path, text)
        return path

    def account_literal(self, public_key: str) -> str:
        """The canonical account literal of an Ed25519 public key."""
        output = self.cli(self.client_config(0), ["tools", "address", "convert", public_key], 60)
        return output.strip().splitlines()[-1].strip()

    def load_accounts(self, count: int, seed: str) -> list[dict[str, Any]]:
        """``count`` load accounts: deterministic keys per pair, one client config each.

        Account ``i`` submits to validator ``i mod 4`` and routes to lane ``i mod 4``.
        """
        clients = self.run_dir / "accounts"
        base = self.run_dir / "accounts-base.toml"
        client_text = self.client_config(0).read_text()
        network_id_file = toml_value(client_text, None, "network_id_file")
        if not network_id_file:
            raise GateError("the localnet client config names no network_id_file")
        network_id = Path(network_id_file).read_text().strip()
        chain = toml_value(client_text, None, "chain")
        write_private(
            base,
            f"chain = {json.dumps(chain)}\nnetwork_id = {json.dumps(network_id)}\n"
            f'torii_url = "http://127.0.0.1:{self.api_port(0)}/"\n'
            f"\n[account]\n{account_network_context(client_text)}",
        )
        names = [f"load{index}" for index in range(count)]
        # Kagami reads the master seed only from an owner-only file (an argument is visible in
        # the process list). The file is created new with mode 0600 in the 0700 run directory
        # and is removed when this call returns or raises.
        seed_file = self.run_dir / "accounts.seed"
        command = [
            str(self.bins["kagami"]),
            "advanced",
            "client-configs",
            "--base-config",
            str(base),
            "--out-dir",
            str(clients),
            "--seed-file",
            str(seed_file),
            "--names",
            ",".join(names),
        ]
        try:
            seed_file.unlink(missing_ok=True)
            flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0)
            with os.fdopen(os.open(seed_file, flags, 0o600), "w") as handle:
                handle.write(hashlib.sha256(f"scaling-accounts:{seed}".encode()).hexdigest() + "\n")
            result = subprocess.run(command, capture_output=True, text=True, check=False, timeout=120)
        finally:
            seed_file.unlink(missing_ok=True)
        if result.returncode != 0:
            raise GateError(f"kagami client-configs failed ({result.returncode})")
        accounts = []
        for index, name in enumerate(names):
            path = clients / f"{name}.toml"
            text = path.read_text()
            text = re.sub(
                r'^torii_url\s*=\s*"[^"]*"',
                f'torii_url = "http://127.0.0.1:{self.api_port(index % VALIDATORS)}/"',
                text,
                count=1,
                flags=re.MULTILINE,
            )
            write_private(path, text)
            public_key = soak.toml_string_value(text, "account", "public_key")
            if not public_key:
                raise GateError(f"{path} has no [account] public_key")
            accounts.append(
                {"index": index, "config": path, "public_key": public_key, "account_id": self.account_literal(public_key)}
            )
        return accounts

    def register_and_fund(self, accounts: Sequence[Mapping[str, Any]], quantity: str) -> dict[str, str]:
        """Register every load account (universal identity only) and mint it fee asset."""
        operator = self.client_config(0)
        funder = self.funder_config()
        asset = self.fee_asset_id()
        for account in accounts:
            self.cli(
                operator,
                ["--fee-payer", "authority", "account", "register", "--id", account["account_id"]],
                180,
            )
            if float(quantity) > 0:
                self.cli(
                    funder,
                    [
                        "--fee-payer",
                        "authority",
                        "ledger",
                        "asset",
                        "mint",
                        "--definition",
                        asset,
                        "--account",
                        account["account_id"],
                        "--quantity",
                        quantity,
                    ],
                    180,
                )
        return {"asset": asset, "quantity": quantity}

    def validator_members(self) -> list[dict[str, str]]:
        """Every validator's BLS-normal consensus key and base64 proof of possession."""
        genesis = json.loads((self.net_dir / "genesis.json").read_text())
        transactions = genesis.get("transactions") if isinstance(genesis, dict) else None
        if not isinstance(transactions, list):
            raise GateError("genesis has no transaction list")
        # RawGenesisTransaction carries topology on each transaction. Keep every
        # proof with its original peer through the policy's canonical sort.
        members = []
        seen = set()
        for transaction in transactions:
            topology = transaction.get("topology", []) if isinstance(transaction, dict) else None
            if not isinstance(topology, list):
                raise GateError("invalid genesis transaction topology")
            for entry in topology:
                peer = entry.get("peer") if isinstance(entry, dict) else None
                proof = entry.get("pop_hex") if isinstance(entry, dict) else None
                # BLS-normal public keys are 48-byte G1 multihashes. Their PoPs
                # are 96-byte G2 signatures, verified by the chain at admission.
                if not isinstance(peer, str) or not re.fullmatch(r"ea0130[0-9a-f]{96}", peer, re.I):
                    raise GateError("invalid genesis BLS-normal validator key")
                if peer.lower() in seen:
                    raise GateError("duplicate genesis validator")
                seen.add(peer.lower())
                if not isinstance(proof, str) or not re.fullmatch(r"(?:0x)?[0-9a-f]{192}", proof, re.I):
                    raise GateError("invalid genesis validator proof of possession")
                pop = bytes.fromhex(proof[-192:])
                members.append({"peer": peer, "pop": base64.b64encode(pop).decode()})
        if len(members) != VALIDATORS:
            raise GateError(f"genesis names {len(members)} validators, expected {VALIDATORS}")
        return members

    def chain_parameters(self) -> Mapping[str, Any]:
        """The chain's committed parameters (``iroha ledger parameter list all``)."""
        return json.loads(self.cli(self.client_config(0), ["ledger", "parameter", "list", "all"], 60))

    def da_layout(self) -> Mapping[str, Any]:
        """The chain's signed data-availability layout (genesis ``sumeragi_context``)."""
        genesis = json.loads((self.net_dir / "genesis.json").read_text())
        layout = (genesis.get("sumeragi_context") or {}).get("da_layout")
        if not isinstance(layout, dict):
            raise GateError("genesis.json has no sumeragi_context.da_layout")
        return layout

    def apply_lane_policy(self, policy: Mapping[str, Any]) -> None:
        """Submit the policy as a governed ``SetParameter`` by the operator account."""
        self.cli(
            self.client_config(0),
            ["--fee-payer", "authority", "ledger", "parameter", "set"],
            180,
            stdin=json.dumps(lane_policy_parameter(policy)),
        )

    def consensus_read(self, index: int, command: str, timeout: float) -> Any:
        """Use Kagami's local operator credential for Torii's operator-only consensus routes."""
        signer = self.net_dir / "runtime" / "operator-signer.key"
        return json.loads(self.cli(
            self.client_config(index),
            ["--operator-private-key-file", str(signer), "--output-format", "json", "ops", "sumeragi", command],
            timeout,
        ))

    def lanes(self, deadline: Optional[float] = None) -> dict[str, Any]:
        """``/v1/sumeragi/lanes`` of every validator (``None`` where it did not answer)."""
        snapshot: dict[str, Any] = {}
        for index in range(self.validators):
            remaining = 3.0 if deadline is None else min(3.0, deadline - time.monotonic())
            snapshot[self.node(index)] = self.consensus_read(index, "lanes", remaining) if remaining > 0 else None
        return snapshot

    def statuses(self) -> dict[str, Any]:
        """``/v1/sumeragi/status`` of every validator."""
        return {
            self.node(index): self.consensus_read(index, "status", 3.0)
            for index in range(self.validators)
        }

    def wait_for_input_slots(self, options: Options, startup_deadline: float) -> None:
        """Prime lazy export gauges during startup. Only the collector's own preflight counts."""
        remaining = startup_deadline - time.monotonic()
        if remaining <= 0 or self.validators != VALIDATORS:
            raise GateError("cannot check all validators' input slots within startup")
        policy = budget.CapturePolicy(options.status_body_bytes, options.metrics_body_bytes)
        # Torii returns the current snapshot and schedules the export refresh. The
        # first scrape can therefore show an uninitialized zero even at genesis.
        # All setup scrapes share one absolute deadline and one wire budget.
        try:
            deadline = probe._Deadline(min(remaining, probe.MAX_TIMEOUT_SECONDS))
            for attempt in range(probe.MAX_METRICS_ATTEMPTS):
                values = set()
                for index in range(self.validators):
                    endpoint = probe.Endpoint.parse(f"http://127.0.0.1:{self.api_port(index)}")
                    raw = probe._fetch(endpoint, "/metrics", deadline, policy)[0]
                    value = metric_value(raw.decode("utf-8"), INPUT_SLOTS_METRIC)
                    del raw
                    if value is None:
                        raise GateError("missing or malformed input slots at startup")
                    values.add(value)
                deadline.remaining()
                if time.monotonic() >= startup_deadline:
                    break
                if len(values - {0}) > 1:
                    raise GateError("validators disagree on positive input slots at startup")
                if 0 not in values:
                    return
                if attempt + 1 < probe.MAX_METRICS_ATTEMPTS:
                    time.sleep(min(0.1 * 2**attempt, deadline.remaining()))
        except (probe.ProbeError, UnicodeError) as error:
            raise GateError("cannot read input slots during startup") from error
        raise GateError("validators did not publish positive input slots during startup")

    def advance_global_chain(self, message: str, timeout_s: float) -> None:
        """Commit one global block: an operator ping transaction, waiting for its commit."""
        self.cli(
            self.client_config(0),
            ["--fee-payer", "authority", "tx", "ping", "--msg", message],
            min(180.0, timeout_s),
        )

    def wait_for_lane_instances(self, lanes: int, timeout_s: float) -> dict[str, Any]:
        """Advance the global chain until every validator runs an unhalted instance of every
        fixed lane; returns the ``/v1/sumeragi/lanes`` snapshot and the pings it took.

        The policy's block creates the fixed lanes' records, which become active two global
        heights later (``specs/sumeragi_lanes.md`` §2.2), and nodes start an instance when they
        apply that height. The chain makes no empty blocks, so the gate commits pings until the
        instances run. Reads and submitted pings share the caller's deadline;
        a response received after it cannot establish readiness.
        """
        deadline = time.monotonic() + timeout_s
        snapshot: dict[str, Any] = {}
        pings = 0
        while time.monotonic() < deadline:
            snapshot = self.lanes(deadline=deadline)
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                break
            if lane_instances_running(snapshot, lanes):
                return {"lanes": snapshot, "pings": pings}
            self.advance_global_chain(f"scaling-lane-activation-{pings}", remaining)
            pings += 1
        raise GateError(
            f"validators did not all run lanes 1..{lanes - 1} within {timeout_s:.0f} s "
            f"after {pings} pings: {json.dumps(snapshot)[-1500:]}"
        )


def lane_instances_running(snapshot: Mapping[str, Any], lanes: int) -> bool:
    """Require all four signers of each distinct fixed lane in the universal data space."""
    expected = {str(lane) for lane in range(1, lanes)}
    if set(snapshot) != {f"peer{index}" for index in range(VALIDATORS)}:
        return False
    pinned = {}
    signers = set()
    for statuses in snapshot.values():
        if not isinstance(statuses, list) or len(statuses) != len(expected):
            return False
        running = set()
        peer_keys = set()
        for status in statuses:
            if not isinstance(status, Mapping):
                return False
            record, instance = status.get("record"), status.get("instance")
            if not isinstance(record, Mapping) or not isinstance(instance, Mapping):
                return False
            lane, identifier = str(record.get("lane")), instance.get("instance")
            signer, committee = instance.get("signer"), record.get("committee")
            if (lane not in expected or instance.get("halted") is not None
                    or record.get("dataspace") != LANE_DATASPACE or record.get("closing") is not None
                    or not record.get("incarnation") or not isinstance(identifier, str)
                    or not _HEX64_RE.fullmatch(identifier) or not isinstance(signer, str) or not signer
                    or not isinstance(committee, list) or len(committee) != VALIDATORS
                    or not any(isinstance(member, Mapping) and member.get("peer") == signer for member in committee)):
                return False
            identity = identifier, record["incarnation"], committee
            if pinned.setdefault(lane, identity) != identity:
                return False
            running.add(lane)
            peer_keys.add(signer)
        if running != expected or (expected and len(peer_keys) != 1):
            return False
        signers.update(peer_keys)
    return (not expected or len(signers) == VALIDATORS) and len({row[0] for row in pinned.values()}) == len(expected)


def applied_lane_blocks(log_root: Path, lanes_snapshot: Mapping[str, Any], since_ms: float, until_ms: float) -> dict[str, int]:
    """Per lane, blocks the validators' audit logs applied for that lane's instance in a window."""
    instances: dict[str, str] = {}
    for statuses in lanes_snapshot.values():
        for status in statuses or []:
            instance = (status.get("instance") or {}).get("instance")
            lane = (status.get("record") or {}).get("lane")
            if isinstance(instance, str) and lane is not None:
                instances[instance.lower().removeprefix("0x")] = str(lane)
    counts: dict[str, int] = {}
    if not log_root.is_dir():
        return counts
    for log in soak_logs.load_node_logs(log_root).values():
        for event in log.applied:
            lane = instances.get(event.instance.lower().removeprefix("0x"))
            if lane is not None and since_ms <= event.ts_ms <= until_ms:
                counts[lane] = counts.get(lane, 0) + 1
    return counts


def probe_config(net: GateNetwork, executable: Path, executable_sha256: str, selected: budget.PerRunResourceBudget) -> dict[str, Any]:
    """The owner-only runtime configuration of the resource probe worker."""
    peers = []
    for index in range(net.validators):
        pid = net.peers[index].pid
        if pid is None:
            raise GateError(f"peer{index} is not running")
        peers.append(
            {
                "peer_id": net.node(index),
                "pid": pid,
                "executable_path": str(executable),
                "executable_sha256": executable_sha256,
                "endpoint": f"http://127.0.0.1:{net.api_port(index)}",
                "headers": {},
            }
        )
    return {"schema": PROBE_CONFIG_SCHEMA, "peers": peers, "resource_budget": budget.run_budget_inputs(selected)}


def load_command(
    iroha: Path,
    operator_config: Path,
    options: Options,
    *,
    invocation_id: str,
    pair: int,
    variant: str,
    seed: str,
    accounts: Sequence[Path],
    observer_config: Path,
    trace: Path,
    journal: Path,
    probe_config_path: Path,
    budget_sha256: str,
    capture_dir: Path,
    python: Path,
) -> list[str]:
    """The exact ``iroha tx load`` invocation of one run."""
    command = [
        str(iroha),
        "--config",
        str(operator_config),
        "--fee-payer",
        "authority",
        "tx",
        "load",
        "--invocation-id",
        invocation_id,
        "--pair-index",
        str(pair),
        "--variant",
        variant,
        "--seed",
        seed,
        "--offered-load-tps",
        decimal_text(options.rate_for(variant)),
        "--warmup-seconds",
        options.warmup_s,
        "--measurement-seconds",
        options.measurement_s,
        "--drain-seconds",
        options.drain_s,
        "--max-submission-lag-ms",
        options.max_submission_lag_ms,
        "--local-observer-config",
        str(observer_config),
        "--trace-out",
        str(trace),
        "--diagnostic-out",
        str(journal),
        "--resource-program",
        str(python),
        "--resource-worker",
        str(NEXUS_DIR / "resource_probe_worker.py"),
        "--resource-config",
        str(probe_config_path),
        "--resource-budget-sha256",
        budget_sha256,
        "--resource-capture-dir",
        str(capture_dir),
        "--resource-interval-ms",
        str(options.resource_interval_ms),
        "--resource-timeout-ms",
        str(options.resource_timeout_ms),
        "--resource-max-start-lag-ms",
        str(options.resource_max_start_lag_ms),
        "--preparation-lookahead",
        str(options.preparation_lookahead),
        "--preparation-concurrency",
        str(options.preparation_concurrency),
        "--preparation-ahead-ms",
        str(options.preparation_ahead_ms),
        "--max-submissions",
        str(options.max_submissions),
        "--max-in-flight",
        str(options.max_in_flight),
        "--max-status-requests",
        str(options.max_status_requests),
        "--poll-interval-ms",
        str(options.poll_interval_ms),
        "--journal-capacity",
        str(options.journal_capacity),
    ]
    for account in accounts:
        command += ["--account-config", str(account)]
    return command


def parse_load_receipt(stdout: str) -> dict[str, Any]:
    """The terminal receipt ``iroha tx load`` prints after publishing its outputs."""
    lines = [line for line in stdout.splitlines() if line.strip()]
    if not lines:
        raise GateError("transaction load printed no terminal receipt")
    receipt = json.loads(lines[-1])
    if receipt.get("operation") != LOAD_RECEIPT_OPERATION or receipt.get("version") != 1:
        raise GateError("transaction load terminal receipt has an unexpected shape")
    return receipt


def run_directory(out: Path, pair: int, variant: str) -> Path:
    """Evidence directory of one run."""
    return out / "runs" / f"pair{pair}-{variant}"


def run_one(
    out: Path,
    options: Options,
    bins: Mapping[str, Path],
    executable: Path,
    executable_sha256: str,
    ledger: budget.EvidenceBudget,
    run_index: int,
    pair: int,
    variant: str,
    pair_secret: str,
) -> dict[str, Any]:
    """Launch one fresh network, collect its load and return its run record."""
    directory = run_directory(out, pair, variant)
    directory.mkdir(mode=0o700, parents=True, exist_ok=False)
    seed = pair_seed(options.seed_namespace, pair)
    lanes = LANES[variant]
    base_api = options.base_api_port + 10 * run_index
    base_p2p = options.base_p2p_port + 10 * run_index
    selected = budget.select_run_budget(ledger, pair, variant)
    record: dict[str, Any] = {
        "schema": RUN_SCHEMA,
        "pair_index": pair,
        "variant": variant,
        "lanes_configured": lanes,
        "validator_workers": options.validator_workers,
        "load_profile": options.load_profile,
        "offered_load_tps": decimal_text(options.rate_for(variant)),
        "seed": seed,
        "status": "failed",
        "failure": None,
        "network": {"validators": VALIDATORS, "base_api_port": base_api, "base_p2p_port": base_p2p},
        "started_at_ms": soak.now_ms(),
    }
    run_bins = dict(bins)
    run_bins["iroha3d"] = executable
    runtime = Path(tempfile.mkdtemp(prefix="iroha-scaling-runtime-")).resolve()
    TERMINATION.protect(runtime)
    net = GateNetwork(runtime, run_bins, VALIDATORS, pair_secret, base_api, base_p2p)
    load_window = (0.0, 0.0)
    try:
        ports = (*range(base_api, base_api + VALIDATORS), *range(base_p2p, base_p2p + VALIDATORS))
        busy = [port for port in ports if not soak.port_free(port)]
        if busy:
            raise GateError(f"ports already in use: {busy}")
        net.generate()
        net.configure_validators(options)
        for index in range(VALIDATORS):
            net.start(index)
        startup_deadline = time.monotonic() + 300
        soak.wait_for_torii(net, timeout_s=300, max_restarts=0)
        net.wait_for_input_slots(options, startup_deadline)
        accounts = net.load_accounts(options.accounts, pair_secret)
        record["funding"] = net.register_and_fund(accounts, options.fund)
        record["accounts"] = [
            {"index": item["index"], "account_id": item["account_id"], "lane": lane_of_account(item["index"], lanes)}
            for item in accounts
        ]
        parameters = net.chain_parameters()
        lane_params = parameters.get("sumeragi") if isinstance(parameters, dict) else None
        if not isinstance(lane_params, dict):
            raise GateError("the chain's parameters have no sumeragi section")
        record["block_cadence_ms"] = lane_params.get("block_cadence_ms")
        if lanes > 1:
            policy = lane_policy(
                lane_params, net.da_layout(), net.validator_members(), [item["account_id"] for item in accounts], lanes
            )
            (runtime / "lane-policy.json").write_text(json.dumps(policy, indent=2))
            record["lane_policy_sha256"] = hashlib.sha256(
                json.dumps(policy, sort_keys=True, separators=(",", ":")).encode()
            ).hexdigest()
            net.apply_lane_policy(policy)
            record["lane_activation_pings"] = net.wait_for_lane_instances(lanes, timeout_s=300)["pings"]
        record["status_before"] = net.statuses()
        lanes_before = net.lanes()
        record["lanes_before"] = lanes_before
        config_path = runtime / "probe-config.json"
        write_private(config_path, json.dumps(probe_config(net, executable, executable_sha256, selected)))
        invocation_id = secrets.token_hex(32)
        command = load_command(
            net.bins["iroha"],
            net.client_config(0),
            options,
            invocation_id=invocation_id,
            pair=pair,
            variant=variant,
            seed=seed,
            accounts=[item["config"] for item in accounts],
            observer_config=net.client_config(VALIDATORS - 1),
            trace=directory / "trace.json",
            journal=directory / "journal.jsonl",
            probe_config_path=config_path,
            budget_sha256=budget.run_budget_sha256(selected),
            capture_dir=directory / "captures",
            python=Path(sys.executable).resolve(),
        )
        schedule_s = float(
            (options.warmup_ns + options.measurement_ns + 2 * options.drain_ns) / NS
        )
        started = soak.now_ms()
        result = subprocess.run(command, capture_output=True, text=True, check=False, timeout=schedule_s + 600)
        load_window = (started, soak.now_ms())
        record["load"] = {
            "invocation_id": invocation_id,
            "exit_code": result.returncode,
            "started_at_ms": load_window[0],
            "finished_at_ms": load_window[1],
        }
        if result.returncode == 0:
            record["load"]["receipt"] = parse_load_receipt(result.stdout)
        record["status_after"] = net.statuses()
        lanes_after = net.lanes()
        record["lanes_after"] = lanes_after
        if result.returncode != 0:
            raise GateError(f"transaction load failed ({result.returncode})")
        record["status"] = "complete"
    except subprocess.SubprocessError as error:
        # A timeout's default message can include key-generation arguments.
        record["failure"] = f"helper failed ({type(error).__name__})"
    except GateError as error:
        record["failure"] = str(error)[-2000:]
    except (OSError, ValueError, RuntimeError) as error:
        # The shared launcher includes child stderr in its exceptions; do not publish it.
        record["failure"] = f"localnet helper failed ({type(error).__name__})"
    finally:
        try:
            try:
                net.stop_all()
            finally:
                net.kill_everything()
            if options.keep_state:
                state = Path(tempfile.mkdtemp(prefix="iroha-scaling-state-", dir=runtime.parent))
                record["state_directory"] = str(state)
                for index in range(net.validators):
                    source = net.state_dir(index)
                    if source.is_dir():
                        source.rename(state / net.node(index))
            record["finished_at_ms"] = soak.now_ms()
            finish_record(directory, record, options, load_window, net.log_dir)
            if record["status"] == "complete":
                print_phase_timings(record, load_window, net.log_dir)
        finally:
            shutil.rmtree(runtime)
            TERMINATION.release(runtime)
    write_bounded_json(directory / "run.json", record, selected.run.run_receipt.max_bytes)
    return record


def print_phase_timings(record: Mapping[str, Any], window: tuple[float, float], log_root: Path) -> None:
    """Report stopped peers' timings without retaining raw logs or changing a run receipt."""
    prefix = f"phases pair {record['pair_index']} {record['variant']}"
    try:
        lanes = record["lanes_after"]
        if not lane_instances_running(lanes, LANES[record["variant"]]):
            raise ValueError("unresolved lanes")
        global_instance, = {record["status_after"][peer]["instance"] for peer in lanes}
        lane_instances = {s["instance"]["instance"] for s in lanes["peer0"]}
        # This harness permits no restarts. Never silently mix boots in the summary.
        logs = [log_root / peer / "boot0.log" for peer in sorted(lanes)]
        summary = phases.scaling_timings(logs, window, global_instance, lane_instances)
        lines = [f"{prefix} {name} {json.dumps(series, sort_keys=True)}" for name, series in sorted(summary.items())]
    except (OSError, ValueError, TypeError, KeyError, IndexError, AttributeError, OverflowError, RecursionError):
        # Log data and parse exceptions may contain private fixture material.
        print(f"{prefix} unavailable")
        return
    for line in lines:
        print(line)


def finish_record(
    directory: Path, record: dict[str, Any], options: Options, load_window: tuple[float, float], log_root: Path
) -> None:
    """Add resource, node-counter and lane observations of a finished run to its record."""
    geometry = options.geometry
    captures = directory / "captures"
    manifests = capture_manifests(captures) if captures.is_dir() else []
    record["resources"] = resource_maxima(manifests, geometry.sample_count)
    window_end = geometry.measurement_ns // geometry.interval_ns + 1
    record["node_counters"] = node_counter_window(captures, manifests, (1, window_end)) if manifests else None
    record["global_blocks_committed"] = committed_blocks(record.get("status_before") or {}, record.get("status_after") or {})
    record["global_ceiling"] = {
        "input_slots": preflight_input_slots(captures, manifests) if manifests else None,
        "block_cadence_ms": record.get("block_cadence_ms"),
    }
    variant = record["variant"]
    applied = (
        applied_lane_blocks(log_root, record.get("lanes_after") or {}, *load_window)
        if LANES[variant] > 1
        else {}
    )
    used, problems = lanes_used(variant, record.get("lanes_before") or {}, record.get("lanes_after") or {}, applied)
    record["lanes"] = {
        "used": used,
        "problems": problems,
        "applied_lane_blocks": applied,
        "frontier_before": lane_frontiers(record.get("lanes_before") or {}),
        "frontier_after": lane_frontiers(record.get("lanes_after") or {}),
    }


# ---------------------------------------------------------------------------------------------
# Plan, verdict and CLI
# ---------------------------------------------------------------------------------------------


def thresholds(profile: str, min_latency_samples: int) -> dict[str, Any]:
    """Only equal offered loads can be compared for F13 qualification."""
    result: dict[str, Any] = {"min_latency_samples": min_latency_samples}
    if profile == "fixed":
        result.update(min_throughput_ratio=str(MIN_THROUGHPUT_RATIO),
                      max_p95_latency_ratio=str(MAX_P95_LATENCY_RATIO),
                      ceiling_tolerance=str(CEILING_TOLERANCE))
    return result


def plan_record(options: Options, bins: Mapping[str, Path], digests: Mapping[str, str], ledger: budget.EvidenceBudget) -> dict[str, Any]:
    """The experiment manifest: options, pinned binaries and sources, and the admitted ledger."""
    return {
        "schema": PLAN_SCHEMA,
        "options": dataclasses.asdict(options),
        "schedule": {
            "variants": {
                variant: {
                    "offered_load_tps": decimal_text(options.rate_for(variant)),
                    "warmup_requests": cohort_count(options.warmup_ns, options.rate_for(variant)),
                    "measurement_requests": cohort_count(options.measurement_ns, options.rate_for(variant)),
                }
                for variant in VARIANTS
            },
            "resource_samples": options.geometry.sample_count,
        },
        "run_order": [{"pair_index": pair, "variant": variant} for pair, variant in run_order(options.pairs)],
        "binaries": {name: {"path": str(path), "sha256": digests[name]} for name, path in bins.items()},
        "worker_sources": {name: sha256_file(NEXUS_DIR / name) for name in WORKER_SOURCES},
        "ledger": {
            "total_bytes": ledger.total_bytes,
            "remaining_bytes": ledger.remaining_bytes,
            "resource_bytes_per_run": ledger.resource_bytes_per_run,
            "captures_per_run": ledger.geometry.captures_per_run,
        },
        "thresholds": thresholds(options.load_profile, options.min_latency_samples),
        "platform": sys.platform,
    }


def options_from_plan(plan: Mapping[str, Any]) -> Options:
    """The options a finished run recorded in its plan."""
    if plan.get("schema") != PLAN_SCHEMA:
        raise GateError("not a scaling gate plan")
    try:
        options = Options(**plan["options"])
    except (KeyError, TypeError) as error:
        raise GateError("missing or malformed scaling plan options") from error
    validate_options(options)
    return options


def judge(out: Path) -> int:
    """Compute the verdict of a finished run directory; write ``verdict.json``."""
    plan = json.loads((out / "plan.json").read_text())
    options = options_from_plan(plan)
    runs: list[dict[str, Any]] = []
    measurements: dict[tuple[int, str], RunMeasurement] = {}
    authorities_by_pair: dict[int, tuple[str, ...]] = {}
    for pair, variant in run_order(options.pairs):
        directory = run_directory(out, pair, variant)
        path = directory / "run.json"
        if not path.exists():
            continue
        rate = options.rate_for(variant)
        run = json.loads(path.read_text())
        if (run.get("pair_index"), run.get("variant"), run.get("load_profile"), run.get("offered_load_tps")) != (
            pair, variant, options.load_profile, decimal_text(rate)
        ):
            run = {"pair_index": pair, "variant": variant, "status": "failed",
                   "failure": "run identity, load profile or offered rate differs from plan"}
        runs.append(run)
        trace_path = directory / "trace.json"
        if run.get("status") != "complete" or not trace_path.exists():
            continue
        try:
            if type(run.get("validator_workers")) is not int or run["validator_workers"] != options.validator_workers:
                raise TraceError("validator worker count differs from plan")
            seed = pair_seed(options.seed_namespace, pair)
            if (run.get("schema"), run.get("pair_index"), run.get("variant"), run.get("seed")) != (
                RUN_SCHEMA, pair, variant, seed
            ):
                raise TraceError("run record belongs to another workload")
            load = run.get("load") or {}
            receipt = load.get("receipt") or {}
            if (load.get("exit_code") != 0 or not load.get("invocation_id")
                    or receipt.get("invocation_id") != load["invocation_id"]
                    or receipt.get("pair_index") != pair or receipt.get("variant") != variant
                    or receipt.get("seed") != seed):
                raise TraceError("terminal receipt belongs to another invocation")
            for path, key, cap in ((trace_path, "trace", options.trace_bytes),
                                   (directory / "journal.jsonl", "collector_journal", options.journal_bytes)):
                size = path.stat().st_size
                if (not 0 < size <= cap or receipt.get(f"{key}_bytes") != size
                        or receipt.get(f"{key}_sha256") != sha256_file(path)):
                    raise TraceError(f"{key} differs from the terminal receipt")
            binaries = plan.get("binaries")
            daemon = binaries.get("iroha3d") if isinstance(binaries, dict) else None
            digest = daemon.get("sha256") if isinstance(daemon, dict) else None
            trace = json.loads(trace_path.read_text())
            measurement = measure_trace(trace, pair_index=pair, variant=variant, seed=seed, schedule=options)
            authorities, manifests = verified_captures(
                directory, options, pair, variant, seed, digest, trace["transactions"]
            )
            if authorities != authorities_by_pair.setdefault(pair, authorities):
                raise TraceError("matched runs used different signing authorities or account order")
            slots = preflight_input_slots(directory / "captures", manifests)
            cadence = run.get("block_cadence_ms")
            if (global_ceiling(slots, cadence) is None
                    or run.get("global_ceiling") != {"input_slots": slots, "block_cadence_ms": cadence}):
                run["global_ceiling"] = None
                raise TraceError("global ceiling differs from preflight slots or recorded block cadence")
            run["resources"] = resource_maxima(manifests, options.geometry.sample_count)
            lanes = run.get("lanes") or {}
            used, problems = lanes_used(variant, run.get("lanes_before") or {}, run.get("lanes_after") or {},
                                        lanes.get("applied_lane_blocks") or {})
            run["lanes"] = {**lanes, "used": used, "problems": problems}
            measurements[(pair, variant)] = measurement
        except (TraceError, ValueError, OSError) as error:
            run["status"] = "failed"
            run["failure"] = f"trace rejected: {error}"
    verdict = evaluate(runs, measurements, options.pairs, options.min_latency_samples, options.rate,
                       load_profile=options.load_profile)
    verdict["plan"] = {"offered_load_tps": options.offered_load_tps, "accounts": options.accounts,
                       "warmup_s": options.warmup_s, "measurement_s": options.measurement_s,
                       "drain_s": options.drain_s, "seed_namespace": options.seed_namespace}
    write_bounded_json(out / "verdict.json", verdict, options.report_bytes)
    summary = {
        "load_profile": options.load_profile,
        "ok": verdict["ok"],
        "release_qualifying": verdict["release_qualifying"],
        "global_ceiling_tps": (verdict["global_ceiling_tps"] or {}).get("decimal"),
        "throughput_ratio": (verdict["throughput_ratio"] or {}).get("decimal"),
        "p95_latency_ratio": (verdict["p95_latency_ratio"] or {}).get("decimal"),
        "failures": verdict["failures"],
        "verdict": str(out / "verdict.json"),
    }
    print(json.dumps(summary, indent=2))
    return EXIT_OK if verdict["ok"] else EXIT_FAIL


def build_parser() -> argparse.ArgumentParser:
    """The command line."""
    parser = argparse.ArgumentParser(
        description=__doc__.split("\n\n")[0], formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--analyze", type=Path, metavar="OUT_DIR", help="recompute the verdict of a finished run")
    parser.add_argument("--out", type=Path, help="new run directory (plan, runs, verdict)")
    parser.add_argument("--bin-dir", type=Path, help="directory with iroha3d, kagami and iroha")
    parser.add_argument("--pairs", type=int, default=PAIRS, help="one-lane/four-lane pairs (release: 5)")
    parser.add_argument("--accounts", type=int, default=8, help="load accounts, a multiple of four (default 8)")
    parser.add_argument("--load-profile", choices=("fixed", "proportional"), default="fixed",
                        help="fixed total rate for F13 or a separate diagnostic at a fixed rate per lane")
    parser.add_argument("--offered-load-tps", help="exact decimal, default 20 total or 4 per lane for proportional")
    parser.add_argument("--warmup", default="10", help="warmup seconds (default 10)")
    parser.add_argument("--measurement", default="40", help="measurement seconds (default 40)")
    parser.add_argument("--drain", default="40", help="drain seconds after warmup and measurement (default 40)")
    parser.add_argument("--max-submission-lag-ms", help="submission lag bound (default: a quarter of the arrival period)")
    parser.add_argument("--resource-interval-ms", type=int, default=2000, help="resource sampling period (default 2000)")
    parser.add_argument("--resource-timeout-ms", type=int, default=1000, help="resource response deadline (default 1000)")
    parser.add_argument("--resource-max-start-lag-ms", type=int, default=500, help="resource start lag bound (default 500)")
    # The 2 GiB ledger charges every cap for all ten runs, including 42 captures per run.
    parser.add_argument("--status-body-bytes", type=int, default=64 * 1024, help="per-peer /status capture cap")
    parser.add_argument("--metrics-body-bytes", type=int, default=512 * 1024, help="per-peer /metrics capture cap")
    parser.add_argument("--journal-bytes", type=int, default=48 * MIB, help="collector journal allocation per run")
    parser.add_argument("--trace-bytes", type=int, default=8 * MIB, help="transaction trace allocation per run")
    parser.add_argument("--receipt-bytes", type=int, default=MIB, help="run receipt allocation per run")
    parser.add_argument("--min-latency-samples", type=int, default=MIN_LATENCY_SAMPLES)
    parser.add_argument("--seed-namespace", help="workload seed namespace (default: random, recorded)")
    parser.add_argument("--fund", default="1000000", help="fee asset minted to every load account")
    parser.add_argument("--base-api-port", type=int, default=19080, help="first Torii port (runs use distinct ranges)")
    parser.add_argument("--base-p2p-port", type=int, default=12337, help="first P2P port (runs use distinct ranges)")
    parser.add_argument("--storage-budget-mb", type=int, default=4096, help="nexus.storage.local_budget_bytes per peer")
    parser.add_argument("--preparation-lookahead", type=int, default=256)
    parser.add_argument("--preparation-concurrency", type=int, default=8)
    parser.add_argument("--preparation-ahead-ms", type=int, default=2000)
    parser.add_argument("--max-submissions", type=int, default=256)
    parser.add_argument("--max-in-flight", type=int, default=4096)
    parser.add_argument("--max-status-requests", type=int, default=64)
    parser.add_argument("--poll-interval-ms", type=int, default=100)
    parser.add_argument("--journal-capacity", type=int, default=4096)
    parser.add_argument("--keep-state", action="store_true", help="retain validator state privately outside the report")
    return parser


def resolve_options(args: argparse.Namespace) -> Options:
    """Options from the command line, with derived defaults, validated."""
    offered = args.offered_load_tps
    if offered is None:
        offered = "4" if args.load_profile == "proportional" else "20"
    rate = exact_decimal(offered, "--offered-load-tps")
    if args.load_profile == "proportional":
        rate *= max(LANES.values())
    if rate <= 0:
        raise ValueError("--offered-load-tps must be positive")
    lag = args.max_submission_lag_ms
    if lag is None:
        lag = decimal_text(Fraction(submission_lag_bound_ns(rate), 1_000_000), 6)
    options = Options(
        pairs=args.pairs,
        accounts=args.accounts,
        load_profile=args.load_profile,
        offered_load_tps=offered,
        warmup_s=args.warmup,
        measurement_s=args.measurement,
        drain_s=args.drain,
        max_submission_lag_ms=lag,
        resource_interval_ms=args.resource_interval_ms,
        resource_timeout_ms=args.resource_timeout_ms,
        resource_max_start_lag_ms=args.resource_max_start_lag_ms,
        status_body_bytes=args.status_body_bytes,
        metrics_body_bytes=args.metrics_body_bytes,
        journal_bytes=args.journal_bytes,
        trace_bytes=args.trace_bytes,
        receipt_bytes=args.receipt_bytes,
        manifest_bytes=MIB,
        report_bytes=4 * MIB,
        min_latency_samples=args.min_latency_samples,
        seed_namespace=args.seed_namespace or secrets.token_hex(8),
        fund=args.fund,
        base_api_port=args.base_api_port,
        base_p2p_port=args.base_p2p_port,
        storage_budget_mb=args.storage_budget_mb,
        # Match iroha_deploy::localnet::config::managed_workers_per_peer.
        # Snapshot once for both variants, including on asymmetric hosts.
        validator_workers=max(1, min(8, (os.cpu_count() or 1) // VALIDATORS)),
        preparation_lookahead=args.preparation_lookahead,
        preparation_concurrency=args.preparation_concurrency,
        preparation_ahead_ms=args.preparation_ahead_ms,
        max_submissions=args.max_submissions,
        max_in_flight=args.max_in_flight,
        max_status_requests=args.max_status_requests,
        poll_interval_ms=args.poll_interval_ms,
        journal_capacity=args.journal_capacity,
        keep_state=args.keep_state,
    )
    validate_options(options)
    return options


def run_gate(args: argparse.Namespace) -> int:
    """Plan, run every pair and judge."""
    try:
        options = resolve_options(args)
    except ValueError as error:
        print(f"sumeragi scaling gate: {error}", file=sys.stderr)
        return EXIT_HARNESS
    if args.out is None:
        print("sumeragi scaling gate: --out is required", file=sys.stderr)
        return EXIT_HARNESS
    out = args.out.resolve()
    if out.exists() and any(out.iterdir()):
        print(f"sumeragi scaling gate: {out} is not empty", file=sys.stderr)
        return EXIT_HARNESS
    out.mkdir(parents=True, exist_ok=True)
    bins = soak.resolve_bins(args.bin_dir)
    try:
        ledger = evidence_budget(options, worker_static_files())
    except budget.BudgetError as error:
        print(f"sumeragi scaling gate: evidence ledger rejected: {error}", file=sys.stderr)
        return EXIT_HARNESS
    executable = out / "bin" / "iroha3d"
    digests = {"iroha3d": pin_executable(bins["iroha3d"], executable)}
    digests.update({name: sha256_file(path) for name, path in bins.items() if name != "iroha3d"})
    pinned = dict(bins)
    pinned["iroha3d"] = executable
    write_bounded_json(out / "plan.json", plan_record(options, pinned, digests, ledger), options.manifest_bytes)
    print(
        f"sumeragi scaling gate: {options.pairs} pair(s), {options.load_profile} load, "
        f"{decimal_text(options.rate_for('one_lane'))}/{decimal_text(options.rate_for('four_lane'))} tps, "
        f"{options.accounts} accounts, seed namespace {options.seed_namespace}, out {out}"
    )
    pair_secrets = {pair: secrets.token_hex(32) for pair in range(1, options.pairs + 1)}
    for run_index, (pair, variant) in enumerate(run_order(options.pairs)):
        print(f"[{time.strftime('%H:%M:%S')}] pair {pair} {variant}: starting")
        try:
            record = run_one(
                out, options, bins, executable, digests["iroha3d"], ledger, run_index, pair, variant, pair_secrets[pair]
            )
        except GateError as error:
            TERMINATION.reraise()
            # The run record itself could not be published; the verdict reports the run as missing.
            print(f"[{time.strftime('%H:%M:%S')}] pair {pair} {variant}: harness error: {error}", file=sys.stderr)
            continue
        # An error of the cleanup can replace the exit that a termination signal raised, and
        # the run then looks failed or missing. No further run starts after the signal.
        TERMINATION.reraise()
        print(f"[{time.strftime('%H:%M:%S')}] pair {pair} {variant}: {record['status']} {record.get('failure') or ''}".rstrip())
    return judge(out)


def main(argv: Optional[Sequence[str]] = None) -> int:
    """Entry point."""
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(line_buffering=True)
    args = build_parser().parse_args(list(sys.argv[1:] if argv is None else argv))
    if args.analyze is not None:
        try:
            return judge(args.analyze.resolve())
        except (GateError, OSError, ValueError) as error:
            print(f"sumeragi scaling gate: {error}", file=sys.stderr)
            return EXIT_HARNESS
    # Installed before the first run writes a key or a seed file.
    with TERMINATION:
        return run_gate(args)


if __name__ == "__main__":
    sys.exit(main())
