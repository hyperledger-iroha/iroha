#!/usr/bin/env python3
"""Submit transaction pings in parallel using the client authority for fees.

Requires Python 3.11+, the matching Iroha CLI and a funded test client in a
writable directory. Per-peer client files are owner-only and temporary.

The script estimates admitted/committed throughput using `/status` and `/metrics`. Those endpoints may
be operator-protected. Without `/metrics` the committed estimate is marked as assumed. Without `/status`
(for example HTTP 401/403) the script still drives load and prints a "submitted" throughput summary from
CLI results, but the run fails, because nothing shows that a transaction was committed.

The exit code is 0 only when every submission succeeded, the queue drained before --drain-timeout and
`/status` counts at least as many approved transactions as the run was asked to submit. A transaction
that was refused, rejected or lost is a shortfall, which is printed and fails the run. The exit code is
3 when the queues refused every missing transaction and the node approved all that they accepted, and 1
for every other failure. The script compares no rate with a target.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import tempfile
import threading
import time
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path
from typing import Optional

DEFAULT_STATUS_URL = "http://127.0.0.1:8080/status"
DEFAULT_METRICS_URL = "http://127.0.0.1:8080/metrics"
# The load fell short only because the transaction queues were full.
QUEUE_REFUSED_EXIT_CODE = 3


def parse_metric_value(metrics_text: str, metric: str) -> Optional[float]:
    """Parse a Prometheus metric value, summing across labeled samples when present."""
    total = 0.0
    found = False
    for raw in metrics_text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if not line.startswith(metric):
            continue
        parts = line.split()
        if len(parts) < 2:
            continue
        name = parts[0]
        value = parts[1]
        if name != metric and not name.startswith(metric + "{"):
            continue
        try:
            total += float(value.strip())
        except ValueError:
            continue
        found = True
    if not found:
        return None
    return total


def extract_status_snapshot(payload: dict) -> dict:
    """Extract core counters from a /status JSON payload."""
    sumeragi = payload.get("sumeragi") or {}
    return {
        "blocks": int(payload.get("blocks", 0) or 0),
        "blocks_non_empty": int(payload.get("blocks_non_empty", 0) or 0),
        "txs_approved": int(payload.get("txs_approved", 0) or 0),
        "txs_rejected": int(payload.get("txs_rejected", 0) or 0),
        "queue_size": int(payload.get("queue_size", 0) or 0),
        "queue_retained_bytes": int(
            payload.get("queue_retained_bytes", sumeragi.get("tx_queue_retained_bytes", 0)) or 0
        ),
        "queue_max_retained_bytes": int(
            payload.get(
                "queue_max_retained_bytes",
                sumeragi.get("tx_queue_max_retained_bytes", 0),
            )
            or 0
        ),
        "queue_saturated": bool(
            payload.get("queue_saturated", sumeragi.get("tx_queue_saturated", False))
        ),
    }


def extract_status_snapshot_with_delta(payload: dict, baseline_queue_size: int) -> tuple[dict, int]:
    """Extract a /status snapshot and its queue-size delta from a baseline."""
    status = extract_status_snapshot(payload)
    return status, status["queue_size"] - baseline_queue_size


def has_drained(sample: dict, baseline_status: dict, submit_end: float, submitted: int) -> bool:
    """Whether a sample taken after the last submission shows the load processed.

    An empty queue alone is not enough: the transactions may not have reached the sampled peer yet, or
    may have been lost, so as many as were submitted must have been approved or rejected.
    """
    status = sample["status"]
    processed = sum(
        status[name] - baseline_status[name] for name in ("txs_approved", "txs_rejected")
    )
    return (
        sample["ts"] >= submit_end
        and status["queue_size"] <= baseline_status["queue_size"]
        and processed >= max(submitted, 1)
    )


@dataclass(frozen=True)
class CommittedEstimate:
    txs: int
    new_blocks: int
    assumed_blocks: int
    first_block_ts: Optional[float]
    last_block_ts: Optional[float]

    def basis(self, block_max: int) -> str:
        """Say what the number is made of."""
        if self.assumed_blocks:
            return (
                f"ASSUMED, not measured: {self.assumed_blocks} of {self.new_blocks} new blocks "
                f"counted as --block-max {block_max} inputs because /metrics gave no input count"
            )
        return "new blocks times the inputs of the latest block at each sample"


def estimate_committed(
    samples: list[dict], baseline_status: dict, block_max: int
) -> CommittedEstimate:
    """Estimate committed inputs from new non-empty blocks, counting the blocks with no input count."""
    txs = 0
    new_blocks = 0
    assumed_blocks = 0
    last_block = baseline_status["blocks_non_empty"]
    first_block_ts = None
    last_block_ts = None
    for sample in samples:
        blocks = sample["status"]["blocks_non_empty"]
        if blocks <= last_block:
            continue
        added = blocks - last_block
        block_inputs = sample["block_inputs"]
        if block_inputs is None:
            assumed_blocks += added
            txs += block_max * added
        else:
            txs += int(round(block_inputs)) * added
        new_blocks += added
        last_block = blocks
        if first_block_ts is None:
            first_block_ts = sample["ts"]
        last_block_ts = sample["ts"]
    return CommittedEstimate(txs, new_blocks, assumed_blocks, first_block_ts, last_block_ts)


@dataclass(frozen=True)
class LoadShard:
    torii_url: str
    status_url: str
    count: int
    parallel: int
    batch_size: int
    batch_interval: float
    client_config: Path
    baseline_queue_size: int


@dataclass(frozen=True)
class LoadShardResult:
    shard: LoadShard
    returncode: int
    stdout: str
    stderr: str
    elapsed: float
    rate_limit_hits: int
    submitted: int
    queue_refused: int
    timed_out: bool


def normalize_torii_url(url: str) -> str:
    stripped = url.rstrip("/")
    return f"{stripped}/"


def split_even(total: int, parts: int) -> list[int]:
    if parts <= 0:
        return []
    base = total // parts
    extra = total % parts
    return [base + (1 if idx < extra else 0) for idx in range(parts)]


def torii_url_from_status(status_url: str) -> str:
    parsed = urllib.parse.urlparse(status_url)
    if not parsed.scheme or not parsed.netloc:
        raise ValueError(f"status url must include scheme and host: {status_url}")
    return normalize_torii_url(f"{parsed.scheme}://{parsed.netloc}")


def request_with_accept(url: str, accept: str) -> urllib.request.Request:
    """Build a URL request that asks Torii for a specific response format."""
    return urllib.request.Request(url, headers={"Accept": accept})


def render_client_config(base_text: str, torii_url: str) -> str:
    lines = base_text.splitlines()
    rendered = []
    replaced = False
    for line in lines:
        if line.strip().startswith("torii_url"):
            rendered.append(f'torii_url = "{torii_url}"')
            replaced = True
        else:
            rendered.append(line)
    if not replaced:
        inserted = False
        for idx, line in enumerate(rendered):
            if line.strip().startswith("chain"):
                rendered.insert(idx + 1, f'torii_url = "{torii_url}"')
                inserted = True
                break
        if not inserted:
            rendered.insert(0, f'torii_url = "{torii_url}"')
    return "\n".join(rendered) + "\n"


def count_rate_limit_hits(output: str) -> int:
    if not output:
        return 0
    hits = output.count("status: 429")
    hits += output.lower().count("too many requests")
    return hits


def is_backpressure_output(output: str) -> bool:
    """Return true when CLI output shows Torii rejected load due queue pressure."""
    if not output:
        return False
    lowered = output.lower()
    return any(
        marker in lowered
        for marker in (
            "status: 429",
            "too many requests",
            "prtry:queue_full",
            "queue_full",
            "queue=saturated",
            "transaction queue is at capacity",
        )
    )


PING_SUBMIT_RE = re.compile(r"Submitted\s+(?P<submitted>\d+)\s*/\s*(?P<attempted>\d+)\s+ping transactions", re.IGNORECASE)


def parse_ping_submitted(output: str) -> Optional[tuple[int, int]]:
    """Return (submitted, attempted) for `iroha tx ping` output."""
    if not output:
        return None
    last = None
    for line in output.splitlines():
        match = PING_SUBMIT_RE.search(line)
        if not match:
            continue
        try:
            submitted = int(match.group("submitted"))
            attempted = int(match.group("attempted"))
        except (TypeError, ValueError):
            continue
        last = (submitted, attempted)
    return last


def main() -> int:
    parser = argparse.ArgumentParser(
        description=(
            "Drive transaction ping load via iroha CLI and estimate admitted/committed throughput "
            "from /status and /metrics. Exit 0 only when /status counts every requested transaction "
            "as approved."
        )
    )
    parser.add_argument("--iroha-bin", default="target/release/iroha")
    parser.add_argument("--client-config", required=True, help="Path to client.toml")
    parser.add_argument("--status-url", default=DEFAULT_STATUS_URL)
    parser.add_argument("--metrics-url", default=DEFAULT_METRICS_URL)
    parser.add_argument(
        "--peer-urls",
        help="Comma-separated Torii URLs to shard load across (overrides --peer-count).",
    )
    parser.add_argument(
        "--peer-count",
        type=int,
        help="Number of peers to shard across (derived from --base-api-port).",
    )
    parser.add_argument("--base-api-port", type=int, default=8080)
    parser.add_argument("--peer-host", default="127.0.0.1")
    parser.add_argument(
        "--per-peer",
        action="store_true",
        default=False,
        help="Treat --count/--parallel as per-peer values when sharding.",
    )
    parser.add_argument("--count", type=int, default=10_000)
    parser.add_argument("--parallel", type=int, default=64)
    parser.add_argument("--msg", default="load-ping")
    parser.add_argument("--no-wait", dest="no_wait", action="store_true", default=True)
    parser.add_argument("--wait", dest="no_wait", action="store_false")
    parser.add_argument("--no-index", dest="no_index", action="store_true", default=True)
    parser.add_argument("--with-index", dest="no_index", action="store_false")
    parser.add_argument(
        "--batch-size",
        type=int,
        default=0,
        help="Batch size for paced submission (0 = submit all at once).",
    )
    parser.add_argument(
        "--batch-interval",
        type=float,
        default=0.0,
        help="Seconds between paced submission batches (0 = submit all at once).",
    )
    parser.add_argument("--poll-interval", type=float, default=0.25)
    parser.add_argument("--drain-timeout", type=float, default=120.0)
    parser.add_argument(
        "--cli-timeout",
        type=float,
        default=60.0,
        help=(
            "Maximum seconds to wait for each `iroha tx ping` subprocess "
            "(0 = wait forever)."
        ),
    )
    parser.add_argument(
        "--queue-soft-limit",
        type=int,
        default=0,
        help=(
            "If >0, pause between batches while (queue_size - baseline_queue_size) exceeds this "
            "value (per shard)."
        ),
    )
    parser.add_argument(
        "--queue-hard-limit",
        type=int,
        default=0,
        help=(
            "If >0, abort load submission when (queue_size - baseline_queue_size) exceeds this "
            "value (per shard)."
        ),
    )
    parser.add_argument(
        "--queue-wait-timeout",
        type=float,
        default=60.0,
        help=(
            "Maximum seconds to wait for the queue to fall below --queue-soft-limit before "
            "aborting that shard batch (0 = wait forever)."
        ),
    )
    parser.add_argument(
        "--block-max",
        type=int,
        default=10_000,
        help=(
            "Inputs assumed for a new block when /metrics gives no input count. The summary marks "
            "an estimate made this way as assumed."
        ),
    )
    parser.add_argument("--log-level", default="INFO")
    parser.add_argument(
        "--continue-on-failure",
        action="store_true",
        default=False,
        help="Continue to stats collection even if ping submissions fail.",
    )
    args = parser.parse_args()

    if args.count <= 0:
        parser.error("--count must be greater than zero")
    if args.parallel <= 0:
        parser.error("--parallel must be greater than zero")
    if args.peer_urls and args.peer_count:
        parser.error("--peer-urls and --peer-count are mutually exclusive")
    if args.peer_count is not None and args.peer_count <= 0:
        parser.error("--peer-count must be greater than zero")
    if args.batch_size < 0:
        parser.error("--batch-size must be >= 0")
    if args.batch_interval < 0:
        parser.error("--batch-interval must be >= 0")
    if (args.batch_size > 0) != (args.batch_interval > 0):
        parser.error("--batch-size and --batch-interval must be set together")
    if args.queue_soft_limit < 0:
        parser.error("--queue-soft-limit must be >= 0")
    if args.queue_hard_limit < 0:
        parser.error("--queue-hard-limit must be >= 0")
    if args.queue_hard_limit and args.queue_soft_limit and args.queue_hard_limit < args.queue_soft_limit:
        parser.error("--queue-hard-limit must be >= --queue-soft-limit")
    if args.queue_wait_timeout < 0:
        parser.error("--queue-wait-timeout must be >= 0")
    if args.cli_timeout < 0:
        parser.error("--cli-timeout must be >= 0")

    peer_urls = []
    if args.peer_urls:
        peer_urls = [
            normalize_torii_url(url.strip())
            for url in args.peer_urls.split(",")
            if url.strip()
        ]
        if not peer_urls:
            parser.error("--peer-urls did not contain any valid entries")
    elif args.peer_count:
        base_host = args.peer_host.rstrip("/")
        if "://" in base_host:
            base_prefix = base_host
        else:
            base_prefix = f"http://{base_host}"
        for idx in range(args.peer_count):
            port = args.base_api_port + idx
            peer_urls.append(normalize_torii_url(f"{base_prefix}:{port}"))
    else:
        peer_urls = [torii_url_from_status(args.status_url)]

    if (args.peer_urls or args.peer_count) and args.status_url == DEFAULT_STATUS_URL:
        args.status_url = urllib.parse.urljoin(peer_urls[0], "status")
    if (args.peer_urls or args.peer_count) and args.metrics_url == DEFAULT_METRICS_URL:
        args.metrics_url = urllib.parse.urljoin(peer_urls[0], "metrics")

    # Keep a fallback list for status polling so one stalled Torii endpoint does not
    # collapse queue-gating or throughput accounting for the whole run.
    status_urls = [args.status_url]
    for torii_url in peer_urls:
        status_url = urllib.parse.urljoin(torii_url, "status")
        if status_url not in status_urls:
            status_urls.append(status_url)

    if args.per_peer:
        count_shards = [args.count for _ in peer_urls]
        parallel_shards = [args.parallel for _ in peer_urls]
        batch_shards = [args.batch_size for _ in peer_urls]
    else:
        count_shards = split_even(args.count, len(peer_urls))
        parallel_shards = split_even(args.parallel, len(peer_urls))
        batch_shards = split_even(args.batch_size, len(peer_urls))

    shard_specs: list[tuple[str, int, int, int]] = []
    for idx, torii_url in enumerate(peer_urls):
        count = count_shards[idx]
        if count == 0:
            continue
        parallel = parallel_shards[idx]
        if parallel <= 0:
            parallel = 1
        batch_size = batch_shards[idx]
        if batch_size <= 0 and args.batch_size > 0:
            batch_size = 1
        shard_specs.append((torii_url, count, parallel, batch_size))

    if not shard_specs:
        parser.error("no load shards configured; check --count and peer settings")

    if len(shard_specs) > 1:
        shard_counts = ", ".join(str(spec[1]) for spec in shard_specs)
        shard_parallel = ", ".join(str(spec[2]) for spec in shard_specs)
        print(f"Sharding load across {len(shard_specs)} peers (counts: {shard_counts})")
        print(f"Parallel per shard: {shard_parallel}")

    def fetch_json(url: str) -> dict:
        request = request_with_accept(url, "application/json")
        with urllib.request.urlopen(request, timeout=5) as resp:
            return json.loads(resp.read().decode("utf-8"))

    def fetch_text(url: str) -> str:
        request = request_with_accept(url, "text/plain")
        with urllib.request.urlopen(request, timeout=5) as resp:
            return resp.read().decode("utf-8")

    preferred_status_url = status_urls[0]

    def fetch_status_with_fallback() -> tuple[dict, str]:
        nonlocal preferred_status_url
        last_exc: Exception | None = None
        last_url = preferred_status_url
        ordered_status_urls = [preferred_status_url] + [
            status_url for status_url in status_urls if status_url != preferred_status_url
        ]
        for status_url in ordered_status_urls:
            try:
                status = fetch_json(status_url)
                preferred_status_url = status_url
                return status, status_url
            except Exception as exc:  # noqa: PERF203
                last_exc = exc
                last_url = status_url
        raise RuntimeError(f"failed to fetch /status from all peers; last={last_url}: {last_exc}")

    status_to_metrics_url: dict[str, str] = {}
    for status_url in status_urls:
        try:
            status_to_metrics_url[status_url] = urllib.parse.urljoin(
                torii_url_from_status(status_url),
                "metrics",
            )
        except Exception:
            status_to_metrics_url[status_url] = args.metrics_url

    snapshots = []
    lock = threading.Lock()
    stop_event = threading.Event()

    try:
        baseline, baseline_source = fetch_status_with_fallback()
        baseline_status = extract_status_snapshot(baseline)
    except Exception as exc:
        baseline_status = None
        baseline_source = None
        if args.queue_soft_limit > 0 or args.queue_hard_limit > 0:
            print(
                f"Warning: failed to read baseline status ({args.status_url}): {exc}; "
                "disabling queue limits."
            )
        else:
            print(
                f"Warning: failed to read baseline status ({args.status_url}): {exc}; "
                "status-based throughput estimates disabled."
            )
    else:
        if baseline_source is not None and baseline_source != args.status_url:
            print(
                f"Info: primary status endpoint unavailable, using fallback {baseline_source}"
            )

    status_enabled = baseline_status is not None

    def poller() -> None:
        while not stop_event.is_set():
            # The sample's time is when it was asked for, so none counts as later than it is.
            requested = time.monotonic()
            try:
                status_raw, status_source = fetch_status_with_fallback()
                status = extract_status_snapshot(status_raw)
            except Exception:
                time.sleep(args.poll_interval)
                continue
            block_inputs = None
            try:
                metrics_raw = fetch_text(status_to_metrics_url.get(status_source, args.metrics_url))
                block_inputs = parse_metric_value(metrics_raw, "sumeragi_global_work_block_inputs")
            except Exception:
                pass
            with lock:
                snapshots.append(
                    {
                        "ts": requested,
                        "status": status,
                        "block_inputs": block_inputs,
                        "status_source": status_source,
                    }
                )
            time.sleep(args.poll_interval)

    thread = None
    if status_enabled:
        thread = threading.Thread(target=poller, name="status-poller", daemon=True)
        thread.start()

    baseline_queue_by_peer: dict[str, int] = {}
    baseline_queue_by_status_url: dict[str, int] = {}
    if status_enabled:
        if baseline_source is not None:
            baseline_queue_by_status_url[baseline_source] = baseline_status["queue_size"]
        for torii_url in peer_urls:
            status_url = urllib.parse.urljoin(torii_url, "status")
            try:
                status_raw = fetch_json(status_url)
                peer_baseline = extract_status_snapshot(status_raw)["queue_size"]
            except Exception:
                peer_baseline = baseline_status["queue_size"]
            baseline_queue_by_peer[torii_url] = peer_baseline
            baseline_queue_by_status_url[status_url] = peer_baseline
    else:
        baseline_queue_by_peer = {torii_url: 0 for torii_url in peer_urls}

    base_config_text = Path(args.client_config).read_text(encoding="utf-8")
    temp_configs: list[Path] = []
    shards: list[LoadShard] = []
    queue_gating_disabled: set[str] = set()

    def wait_for_queue(shard: LoadShard) -> bool:
        if not status_enabled:
            return True
        if shard.torii_url in queue_gating_disabled:
            return True
        if args.queue_soft_limit <= 0 and args.queue_hard_limit <= 0:
            return True
        deadline = None
        if args.queue_wait_timeout > 0:
            deadline = time.monotonic() + args.queue_wait_timeout
        while True:
            try:
                status_raw = fetch_json(shard.status_url)
                status, delta = extract_status_snapshot_with_delta(
                    status_raw,
                    shard.baseline_queue_size,
                )
            except Exception:
                fallback = None
                try:
                    fallback_raw, fallback_source = fetch_status_with_fallback()
                    fallback_baseline_queue_size = baseline_queue_by_status_url.get(
                        fallback_source,
                        baseline_status["queue_size"],
                    )
                    fallback = extract_status_snapshot_with_delta(
                        fallback_raw,
                        fallback_baseline_queue_size,
                    )
                except Exception:
                    fallback = None

                if fallback is not None:
                    status, delta = fallback
                else:
                    if deadline is not None and time.monotonic() >= deadline:
                        print(
                            f"Shard {shard.torii_url}: failed to fetch /status within "
                            f"{args.queue_wait_timeout}s; disabling queue gating for this shard."
                        )
                        queue_gating_disabled.add(shard.torii_url)
                        return True
                    time.sleep(args.poll_interval)
                    continue

            if args.queue_hard_limit > 0 and delta > args.queue_hard_limit:
                print(
                    f"Shard {shard.torii_url}: queue delta {delta} exceeds hard limit "
                    f"{args.queue_hard_limit}; aborting shard."
                )
                return False
            if status["queue_saturated"]:
                if deadline is not None and time.monotonic() >= deadline:
                    retained = status["queue_retained_bytes"]
                    retained_limit = status["queue_max_retained_bytes"]
                    print(
                        f"Shard {shard.torii_url}: queue stayed saturated before timeout "
                        f"(retained_bytes={retained}, max_retained_bytes={retained_limit}); "
                        "aborting shard."
                    )
                    return False
                time.sleep(args.poll_interval)
                continue
            if args.queue_soft_limit > 0 and delta > args.queue_soft_limit:
                if deadline is not None and time.monotonic() >= deadline:
                    print(
                        f"Shard {shard.torii_url}: queue delta {delta} did not fall below soft "
                        f"limit {args.queue_soft_limit} before timeout; aborting shard."
                    )
                    return False
                time.sleep(args.poll_interval)
                continue
            return True

    def run_ping_shard(shard: LoadShard) -> LoadShardResult:
        ping_cmd = [
            args.iroha_bin,
            "--config",
            str(shard.client_config),
            "--fee-payer",
            "authority",
            "tx",
            "ping",
            "--msg",
            args.msg,
            "--log-level",
            args.log_level,
        ]
        if args.no_wait:
            ping_cmd.append("--no-wait")
        if args.no_index:
            ping_cmd.append("--no-index")

        stdout_chunks = []
        stderr_chunks = []
        rate_limit_hits = 0
        returncode = 0
        submitted = 0
        queue_refused = 0
        timed_out = False
        start = time.monotonic()

        def run_batch(batch_count: int, parallel: int) -> subprocess.CompletedProcess[str]:
            cmd = ping_cmd + [
                "--count",
                str(batch_count),
                "--parallel",
                str(parallel),
            ]
            timeout = None if args.cli_timeout <= 0 else args.cli_timeout
            try:
                return subprocess.run(
                    cmd,
                    check=False,
                    capture_output=True,
                    text=True,
                    timeout=timeout,
                )
            except subprocess.TimeoutExpired as exc:
                stdout = exc.stdout or ""
                stderr = exc.stderr or ""
                if isinstance(stdout, bytes):
                    stdout = stdout.decode("utf-8", errors="replace")
                if isinstance(stderr, bytes):
                    stderr = stderr.decode("utf-8", errors="replace")
                stderr = (
                    stderr
                    + f"\ncli-timeout after {args.cli_timeout:.2f}s: {' '.join(cmd)}\n"
                )
                return subprocess.CompletedProcess(
                    cmd,
                    returncode=124,
                    stdout=stdout,
                    stderr=stderr,
                )

        def extract_submitted(
            combined_output: str,
            attempted: int,
            returncode: int,
        ) -> int:
            parsed = parse_ping_submitted(combined_output)
            if parsed is not None:
                submitted_count, attempted_count = parsed
                # Trust the CLI when present, but keep it within reasonable bounds.
                if attempted_count > 0:
                    return max(0, min(submitted_count, attempted_count))
            if returncode == 0:
                return attempted
            return 0

        paced = shard.batch_size > 0 and shard.batch_interval > 0
        parallel = shard.parallel
        batch_size = shard.batch_size if paced else shard.count
        attempted = 0
        while attempted < shard.count:
            if not wait_for_queue(shard):
                returncode = 2
                break
            batch = min(batch_size, shard.count - attempted)
            attempted += batch
            batch_start = time.monotonic()
            result = run_batch(batch, parallel)
            stdout = result.stdout or ""
            stderr = result.stderr or ""
            stdout_chunks.append(stdout)
            stderr_chunks.append(stderr)
            combined = stdout + stderr
            batch_rate_limits = count_rate_limit_hits(combined)
            batch_backpressure = is_backpressure_output(combined)
            rate_limit_hits += batch_rate_limits
            batch_submitted = extract_submitted(combined, batch, result.returncode)
            submitted += batch_submitted
            if result.returncode == 124:
                timed_out = True
            # A full queue does not end the load window: keep attempting the remaining batches.
            # What the queue refused is still a shortfall at the end of the run.
            if returncode == 0 and result.returncode != 0 and not batch_backpressure:
                returncode = result.returncode

            missing = batch - batch_submitted
            refused_by_queue = batch_backpressure
            if (
                missing > 0
                and not batch_backpressure
                and batch_rate_limits == 0
                and result.returncode not in (124, 2)
                and parallel > 1
            ):
                retry_parallel = max(1, parallel // 2)
                retry = run_batch(missing, retry_parallel)
                r_stdout = retry.stdout or ""
                r_stderr = retry.stderr or ""
                stdout_chunks.append(r_stdout)
                stderr_chunks.append(r_stderr)
                r_combined = r_stdout + r_stderr
                r_limits = count_rate_limit_hits(r_combined)
                r_backpressure = is_backpressure_output(r_combined)
                rate_limit_hits += r_limits
                r_submitted = extract_submitted(r_combined, missing, retry.returncode)
                submitted += r_submitted
                missing -= r_submitted
                refused_by_queue = r_backpressure
                if retry.returncode == 124:
                    timed_out = True
                if returncode == 0 and retry.returncode != 0 and not r_backpressure:
                    returncode = retry.returncode
                # If the retry also fails, reduce parallelism for subsequent batches.
                if missing > 0 and not r_backpressure and retry_parallel > 1:
                    parallel = retry_parallel
            if refused_by_queue:
                queue_refused += missing

            if paced:
                elapsed = time.monotonic() - batch_start
                sleep_for = shard.batch_interval - elapsed
                if sleep_for > 0:
                    time.sleep(sleep_for)

        elapsed = time.monotonic() - start
        return LoadShardResult(
            shard=shard,
            returncode=returncode,
            stdout="".join(stdout_chunks),
            stderr="".join(stderr_chunks),
            elapsed=elapsed,
            rate_limit_hits=rate_limit_hits,
            submitted=submitted,
            queue_refused=queue_refused,
            timed_out=timed_out,
        )

    results = []
    submit_failed = False
    try:
        for torii_url, count, parallel, batch_size in shard_specs:
            rendered = render_client_config(base_config_text, torii_url)
            # Preserve the generated client's relative genesis.expected_hash binding.
            with tempfile.NamedTemporaryFile(
                "w", dir=Path(args.client_config).parent, delete=False, suffix=".toml",
                encoding="utf-8",
            ) as handle:
                temp_path = Path(handle.name)
                temp_configs.append(temp_path)
                handle.write(rendered)
            shards.append(
                LoadShard(
                    torii_url=torii_url,
                    status_url=urllib.parse.urljoin(torii_url, "status"),
                    count=count,
                    parallel=parallel,
                    batch_size=batch_size,
                    batch_interval=args.batch_interval,
                    client_config=temp_path,
                    baseline_queue_size=baseline_queue_by_peer.get(
                        torii_url,
                        baseline_status["queue_size"] if baseline_status is not None else 0,
                    ),
                )
            )

        submit_start = time.monotonic()
        with ThreadPoolExecutor(max_workers=len(shards)) as executor:
            for result in executor.map(run_ping_shard, shards):
                results.append(result)
                if result.stdout:
                    print(result.stdout, end="")
                if result.stderr:
                    print(result.stderr, end="")
                if result.returncode != 0:
                    submit_failed = True
        submit_end = time.monotonic()
        submit_elapsed = submit_end - submit_start
    finally:
        for path in temp_configs:
            path.unlink(missing_ok=True)

    if submit_failed and not args.continue_on_failure:
        stop_event.set()
        if thread is not None:
            thread.join(timeout=2)
        print("load submission failed")
        return 1

    submitted_total = sum(result.submitted for result in results)
    drained = False
    if status_enabled:
        drain_deadline = time.monotonic() + args.drain_timeout
        while True:
            with lock:
                drained = bool(snapshots) and has_drained(
                    snapshots[-1], baseline_status, submit_end, submitted_total
                )
            if drained or time.monotonic() >= drain_deadline:
                break
            time.sleep(args.poll_interval)

    stop_event.set()
    if thread is not None:
        thread.join(timeout=2)

    with lock:
        samples = list(snapshots)

    submit_tps = submitted_total / max(submit_elapsed, 1e-6)
    total_rate_limits = sum(result.rate_limit_hits for result in results)
    total_timeouts = sum(1 for result in results if result.timed_out)

    if not status_enabled or not samples:
        print("Load summary")
        print(f"- submitted: {submitted_total} tx in {submit_elapsed:.2f}s ({submit_tps:.1f} tps)")
        print(f"- rate_limit_hits (status 429): {total_rate_limits}")
        if total_timeouts:
            print(f"- cli_timeouts: {total_timeouts} shard(s)")
        if not status_enabled:
            print("- status: unavailable (skipping admitted/committed estimates)")
            print(
                "load run failed: /status was not readable, so nothing shows that a transaction "
                "was committed"
            )
            return 1
        print("- status: sampling failed (skipping admitted/committed estimates)")
        print("load run failed: /status gave no sample after the baseline")
        return 1

    start_ts = samples[0]["ts"]
    end_ts = samples[-1]["ts"]
    elapsed = max(end_ts - start_ts, 1e-6)
    final_status = samples[-1]["status"]

    admitted = final_status["txs_approved"] - baseline_status["txs_approved"]
    rejected = final_status["txs_rejected"] - baseline_status["txs_rejected"]
    admit_tps = admitted / elapsed

    estimate = estimate_committed(samples, baseline_status, args.block_max)
    first_block_ts = estimate.first_block_ts
    last_block_ts = estimate.last_block_ts
    if first_block_ts is None or last_block_ts is None or last_block_ts <= first_block_ts:
        commit_window = elapsed
    else:
        commit_window = last_block_ts - first_block_ts
    commit_tps = estimate.txs / max(commit_window, 1e-6)

    print("Load summary")
    print(f"- submitted: {submitted_total} tx in {submit_elapsed:.2f}s ({submit_tps:.1f} tps)")
    print(f"- admitted: {admitted} tx in {elapsed:.2f}s ({admit_tps:.1f} tps)")
    print(f"- rejected: {rejected} tx")
    print(
        f"- committed estimate: {estimate.txs} tx in {commit_window:.2f}s ({commit_tps:.1f} tps); "
        f"{estimate.basis(args.block_max)}"
    )
    print(
        f"- blocks_non_empty delta: {final_status['blocks_non_empty'] - baseline_status['blocks_non_empty']}"
    )
    print(f"- queue_size: baseline {baseline_status['queue_size']} -> final {final_status['queue_size']}")
    print(f"- rate_limit_hits (status 429): {total_rate_limits}")
    if total_timeouts:
        print(f"- cli_timeouts: {total_timeouts} shard(s)")

    problems = []
    if submit_failed:
        problems.append("a submission failed")
    if not drained:
        problems.append(f"the load was not processed within --drain-timeout {args.drain_timeout:g}s")
    requested = sum(shard.count for shard in shards)
    if admitted < requested:
        problems.append(
            f"{requested - admitted} of {requested} requested transactions were not approved in a "
            f"block (submitted {submitted_total}, rejected {rejected})"
        )
    if problems:
        print(f"load run failed: {'; '.join(problems)}")
        queue_refused = sum(result.queue_refused for result in results)
        if (
            not submit_failed
            and not total_timeouts
            and drained
            and admitted >= submitted_total
            and queue_refused == requested - submitted_total
        ):
            print(f"the queues refused all {queue_refused} missing transactions")
            return QUEUE_REFUSED_EXIT_CODE
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
