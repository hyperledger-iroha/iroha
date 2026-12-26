#!/usr/bin/env python3
"""Check that a deployment's own Prometheus server watches its SoraCloud nodes.

The check reads the server's query and rules APIs. It accepts no written claims: a node that is
not scraped, a missing series, a rule that is not loaded and an alert that fires are all failures.
It changes nothing on the server or on the nodes.
"""

from __future__ import annotations

import argparse
import json
import math
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any, NamedTuple

ROOT = Path(__file__).resolve().parents[2]
RULES = ROOT / "dashboards/alerts/soracloud_rules.yml"
RULE_GROUP = "soracloud"
# Every node that runs the SoraCloud runtime exports these after its first pass.
REQUIRED_SERIES = (
    "soracloud_hosting_state",
    "soracloud_failed_workloads",
    "soracloud_local_replicas",
    "soracloud_local_replicas_without_egress",
    "soracloud_local_lease_remaining_blocks",
    "soracloud_service_leases",
    "soracloud_service_egress_remaining_percent",
    "soracloud_last_clean_pass_timestamp_seconds",
    "soracloud_runtime_passes_total",
    "soracloud_guest_starts_total",
    "soracloud_guest_replacements_total",
)
# A canary service has four replicas, and each needs a host of its own.
DEFAULT_HOSTS = 4
# The same bound as the alert `SoracloudRuntimeStalled`.
MAX_PASS_AGE_SECONDS = 900
MAX_RESPONSE_BYTES = 16 * 1024 * 1024
REQUEST_TIMEOUT_SECONDS = 10


class CheckError(Exception):
    """The server did not answer in a way that can be checked."""


class Rule(NamedTuple):
    """One alert as the repository defines it."""

    expression: str
    hold_seconds: int
    severity: str


def read_rules(text: str) -> dict[str, Rule]:
    """Read the checked-in rules file, in which every expression takes one line."""
    rules: dict[str, Rule] = {}
    for block in re.split(r"^ +- alert: ", text, flags=re.MULTILINE)[1:]:
        name = block.split("\n", 1)[0].strip()
        fields = {
            field: re.search(rf"^ +{field}: (.+)$", block, flags=re.MULTILINE)
            for field in ("expr", "for", "severity")
        }
        hold = re.fullmatch(r"(\d+)m", fields["for"].group(1)) if fields["for"] else None
        if name in rules or hold is None or not fields["expr"] or not fields["severity"]:
            raise CheckError(f"cannot read alert {name!r} from the rules file")
        rules[name] = Rule(
            fields["expr"].group(1).strip(),
            int(hold.group(1)) * 60,
            fields["severity"].group(1).strip(),
        )
    if not rules:
        raise CheckError("the rules file defines no alerts")
    return rules


class Prometheus:
    """Read-only client of one Prometheus server."""

    def __init__(self, base_url: str) -> None:
        parts = urllib.parse.urlsplit(base_url)
        if parts.scheme not in ("http", "https") or not parts.hostname:
            raise CheckError("--prometheus-url must be an http or https URL")
        if parts.username is not None or parts.password is not None:
            raise CheckError("--prometheus-url must not contain credentials")
        if parts.query or parts.fragment:
            raise CheckError("--prometheus-url must not contain a query or fragment")
        self.base_url = base_url.rstrip("/")
        # An ambient proxy could answer in place of the named server.
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def get(self, path: str, parameters: dict[str, str]) -> Any:
        url = f"{self.base_url}/api/v1/{path}?{urllib.parse.urlencode(parameters)}"
        try:
            with self.opener.open(url, timeout=REQUEST_TIMEOUT_SECONDS) as response:
                body = response.read(MAX_RESPONSE_BYTES + 1)
        except urllib.error.HTTPError as error:
            raise CheckError(f"Prometheus answered {path} with status {error.code}") from error
        except OSError as error:
            raise CheckError(f"cannot reach Prometheus at {self.base_url}: {error}") from error
        if len(body) > MAX_RESPONSE_BYTES:
            raise CheckError(f"the Prometheus answer to {path} is too large")
        try:
            payload = json.loads(body)
        except ValueError as error:
            raise CheckError(f"the Prometheus answer to {path} is not JSON") from error
        if not isinstance(payload, dict) or payload.get("status") != "success":
            raise CheckError(f"Prometheus reports a failed {path} request")
        return payload.get("data")

    def vector(self, expression: str) -> list[tuple[dict[str, str], float]]:
        data = self.get("query", {"query": expression})
        try:
            if data["resultType"] != "vector":
                raise ValueError("not a vector")
            samples = [(dict(item["metric"]), float(item["value"][1])) for item in data["result"]]
        except (KeyError, IndexError, TypeError, ValueError) as error:
            raise CheckError(f"Prometheus gave no instant vector for {expression}") from error
        return samples


def by_instance(samples: list[tuple[dict[str, str], float]]) -> dict[str, list[tuple[dict[str, str], float]]]:
    """Group samples by the scraped node."""
    grouped: dict[str, list[tuple[dict[str, str], float]]] = {}
    for labels, value in samples:
        grouped.setdefault(labels.get("instance", ""), []).append((labels, value))
    return grouped


def check_nodes(server: Prometheus, job: str, hosts: int, now: float) -> tuple[list[str], dict[str, Any]]:
    """Check what the server holds about each node of `job`."""
    selector = f"{{job={json.dumps(job)}}}"
    problems: list[str] = []
    targets = {labels.get("instance", ""): value for labels, value in server.vector(f"up{selector}")}
    problems += [f"{node} is not being scraped" for node, up in sorted(targets.items()) if up != 1]
    if not targets:
        return [f"Prometheus scrapes no target of job {job!r}"], {}

    series = {name: by_instance(server.vector(name + selector)) for name in REQUIRED_SERIES}
    nodes: dict[str, Any] = {}
    for node in sorted(targets):
        missing = [name for name in REQUIRED_SERIES if node not in series[name]]
        if missing:
            problems.append(f"{node} does not export {', '.join(missing)}")
            continue
        states = [
            labels.get("state", "")
            for labels, value in series["soracloud_hosting_state"][node]
            if value == 1
        ]
        if len(states) != 1:
            problems.append(f"{node} reports {len(states)} hosting states instead of one")
        elif states[0] in ("fenced", "stopping"):
            problems.append(f"hosting on {node} is {states[0]}")
        for labels, value in series["soracloud_failed_workloads"][node]:
            if value != 0:
                problems.append(f"{node} reports {value:g} failed {labels.get('kind', '')} workloads")
        age = now - series["soracloud_last_clean_pass_timestamp_seconds"][node][0][1]
        # A NaN sample must fail too.
        if not -60 <= age <= MAX_PASS_AGE_SECONDS or math.isnan(age):
            problems.append(f"the last clean pass of {node} was {age:.0f} seconds ago")
        nodes[node] = {
            "hosting": states[0] if len(states) == 1 else None,
            "last_clean_pass_age_seconds": round(age) if math.isfinite(age) else None,
            "replicas": {
                labels.get("health", ""): value
                for labels, value in series["soracloud_local_replicas"][node]
            },
        }
    hosting = sum(node["hosting"] == "hosting" for node in nodes.values())
    if hosting < hosts:
        problems.append(f"{hosting} nodes host guests, but {hosts} are required")
    return problems, nodes


def check_rules(server: Prometheus, expected: dict[str, Rule]) -> tuple[list[str], dict[str, str]]:
    """Check that the server evaluates the repository's rules and that none of them fires."""
    try:
        loaded = {
            rule["name"]: rule
            for group in server.get("rules", {"type": "alert"})["groups"]
            if group["name"] == RULE_GROUP
            for rule in group["rules"]
        }
    except (KeyError, TypeError) as error:
        raise CheckError("Prometheus gave no readable list of rules") from error
    problems: list[str] = []
    states: dict[str, str] = {}
    for name, rule in expected.items():
        actual = loaded.get(name)
        if actual is None:
            problems.append(f"alert {name} is not loaded")
            continue
        same = (
            "".join(str(actual.get("query")).split()) == "".join(rule.expression.split())
            and actual.get("duration") == rule.hold_seconds
            and (actual.get("labels") or {}).get("severity") == rule.severity
        )
        states[name] = str(actual.get("state"))
        if not same:
            problems.append(f"alert {name} differs from {RULES.relative_to(ROOT)}")
        if actual.get("health") != "ok":
            problems.append(f"alert {name} is not evaluated: health is {actual.get('health')}")
        elif states[name] != "inactive":
            problems.append(f"alert {name} is {states[name]}")
    return problems, states


def main(argv: list[str] | None = None) -> int:
    """Run the check and return a process status."""
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--prometheus-url", required=True, help="base URL of the Prometheus server")
    parser.add_argument("--job", required=True, help="scrape job of the Iroha nodes")
    parser.add_argument(
        "--hosts",
        type=int,
        default=DEFAULT_HOSTS,
        help=f"nodes that must host guests (default: {DEFAULT_HOSTS})",
    )
    parser.add_argument("--out", type=Path, help="write what was observed to this new file")
    args = parser.parse_args(argv)
    if args.hosts < 1:
        parser.error("--hosts must be at least 1")
    # Without this check a finished observation would be lost.
    if args.out is not None and (args.out.is_symlink() or args.out.exists()):
        print(f"ERROR: {args.out} already exists", file=sys.stderr)
        return 1
    if args.out is not None and not args.out.parent.is_dir():
        print(f"ERROR: {args.out.parent} is not a directory", file=sys.stderr)
        return 1
    try:
        server = Prometheus(args.prometheus_url)
        now = time.time()
        problems, nodes = check_nodes(server, args.job, args.hosts, now)
        rule_problems, alerts = check_rules(server, read_rules(RULES.read_text(encoding="utf-8")))
    except CheckError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1
    problems += rule_problems
    if args.out is not None:
        observed = {
            "schema_version": 1,
            "observed_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now)),
            "prometheus": server.base_url,
            "job": args.job,
            "nodes": nodes,
            "alerts": alerts,
            "problems": problems,
        }
        try:
            with args.out.open("x", encoding="utf-8") as output:
                json.dump(observed, output, indent=2, sort_keys=True)
                output.write("\n")
        except OSError as error:
            problems.append(f"cannot write {args.out}: {error}")
    if problems:
        print("ERROR: SoraCloud is not observed as production requires:", file=sys.stderr)
        for problem in problems:
            print(f"- {problem}", file=sys.stderr)
        return 1
    print(f"Prometheus watches {len(nodes)} SoraCloud nodes with {len(alerts)} quiet alerts.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
