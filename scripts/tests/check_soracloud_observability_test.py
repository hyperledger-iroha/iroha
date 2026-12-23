"""Tests for scripts/ci/check_soracloud_observability.py and the files it relies on."""

from __future__ import annotations

import copy
import http.server
import importlib.util
import json
import re
import shutil
import socket
import subprocess
import threading
import time
import urllib.parse
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "check_soracloud_observability", ROOT / "scripts/ci/check_soracloud_observability.py"
)
assert SPEC and SPEC.loader
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)

RULES = MODULE.read_rules(MODULE.RULES.read_text(encoding="utf-8"))
NODES = [f"node{index}:8080" for index in range(1, 5)]
JOB = "iroha"


def node_series(node: str) -> dict[str, list[tuple[dict[str, str], float]]]:
    """What one healthy host exports."""
    base = {"job": JOB, "instance": node}
    return {
        "up": [(base, 1)],
        "soracloud_hosting_state": [
            ({**base, "state": state}, float(state == "hosting"))
            for state in ("disabled", "fenced", "hosting", "stopping")
        ],
        "soracloud_failed_workloads": [({**base, "kind": "service"}, 0), ({**base, "kind": "apartment"}, 0)],
        "soracloud_local_replicas": [({**base, "health": "healthy"}, 1), ({**base, "health": "degraded"}, 0)],
        "soracloud_local_replicas_without_egress": [(base, 0)],
        "soracloud_local_lease_remaining_blocks": [(base, 80_000)],
        "soracloud_service_leases": [
            ({**base, "status": "active"}, 1),
            ({**base, "status": "exhausted"}, 0),
            ({**base, "status": "expired"}, 3),
        ],
        "soracloud_service_egress_remaining_percent": [(base, 64)],
        "soracloud_last_clean_pass_timestamp_seconds": [(base, time.time())],
        "soracloud_runtime_passes_total": [({**base, "result": "success"}, 9)],
        "soracloud_guest_starts_total": [({**base, "result": "success"}, 1)],
        "soracloud_guest_replacements_total": [({**base, "reason": "exit"}, 0)],
    }


def deployment() -> dict:
    """A deployment in which four nodes host and every rule is loaded and quiet."""
    series: dict = {}
    for node in NODES:
        for name, samples in node_series(node).items():
            series.setdefault(name, []).extend(samples)
    rules = [
        {
            "name": name, "query": rule.expression, "duration": rule.hold_seconds,
            "labels": {"severity": rule.severity}, "health": "ok", "state": "inactive",
        }
        for name, rule in RULES.items()
    ]
    return {"series": series, "groups": [{"name": "soracloud", "rules": rules}]}


@contextmanager
def serve(handler: type[http.server.BaseHTTPRequestHandler]) -> Iterator[str]:
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield f"http://127.0.0.1:{server.server_port}"
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


@contextmanager
def prometheus(state: dict) -> Iterator[str]:
    """Serve `state` in the shape of the Prometheus HTTP API."""

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            url = urllib.parse.urlsplit(self.path)
            if url.path == "/api/v1/rules":
                data = {"groups": state["groups"]}
            else:
                query = urllib.parse.parse_qs(url.query)["query"][0]
                name = query.removesuffix(f'{{job="{JOB}"}}')
                assert name != query, "every query must select the job"
                data = {
                    "resultType": "vector",
                    "result": [
                        {"metric": labels, "value": [0, str(value)]}
                        for labels, value in state["series"].get(name, [])
                    ],
                }
            body = state.get("raw") or json.dumps({"status": "success", "data": data}).encode()
            self.send_response(state.get("status", 200))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_args: object) -> None:
            pass

    with serve(Handler) as url:
        yield url


def run(url: str, *options: str) -> int:
    return MODULE.main(["--prometheus-url", url, "--job", JOB, *options])


def test_a_watched_deployment_passes_and_records_what_was_seen(tmp_path: Path) -> None:
    out = tmp_path / "observed.json"
    with prometheus(deployment()) as url:
        assert run(url, "--out", str(out)) == 0
    observed = json.loads(out.read_text(encoding="utf-8"))
    assert set(observed["nodes"]) == set(NODES)
    assert observed["alerts"] == dict.fromkeys(RULES, "inactive")
    assert observed["problems"] == []


def test_an_unusable_output_path_is_reported_in_one_line_before_any_query(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    taken = tmp_path / "observed.json"
    taken.write_text("earlier")
    for out, reason in ((taken, "already exists"), (tmp_path / "none" / "o.json", "is not a directory")):
        # Nothing listens there, so a query would give another error.
        assert run("http://127.0.0.1:1", "--out", str(out)) == 1
        [line] = capsys.readouterr().err.splitlines()
        assert line.startswith("ERROR: ") and line.endswith(reason)
    assert taken.read_text() == "earlier"


def test_a_file_that_appears_during_the_check_does_not_hide_its_result(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    out = tmp_path / "observed.json"
    check = MODULE.check_rules

    def check_rules(*arguments: object) -> tuple[list[str], dict[str, str]]:
        out.write_text("another run")
        return check(*arguments)

    monkeypatch.setattr(MODULE, "check_rules", check_rules)
    state = deployment()
    replace("soracloud_failed_workloads", NODES[0], 2, kind="service")(state)
    with prometheus(state) as url:
        assert run(url, "--out", str(out)) == 1
    errors = capsys.readouterr().err
    assert "2 failed service workloads" in errors and "cannot write" in errors
    assert out.read_text() == "another run"


def replace(name: str, node: str, value: float, **labels: str):
    def apply(state: dict) -> None:
        wanted = {"job": JOB, "instance": node, **labels}
        samples = [sample for sample in state["series"][name] if sample[0] != wanted]
        assert len(samples) + 1 == len(state["series"][name])
        state["series"][name] = [*samples, (wanted, value)]
    return apply


def drop(name: str, node: str):
    def apply(state: dict) -> None:
        state["series"][name] = [s for s in state["series"][name] if s[0]["instance"] != node]
    return apply


def change_rule(**fields: object):
    return lambda state: state["groups"][0]["rules"][0].update(fields)


@pytest.mark.parametrize(
    ("change", "expected"),
    [
        (replace("up", NODES[1], 0), "node2:8080 is not being scraped"),
        (lambda state: state["series"].clear(), "scrapes no target of job 'iroha'"),
        (drop("soracloud_hosting_state", NODES[0]), "node1:8080 does not export soracloud_hosting_state"),
        (drop("soracloud_guest_starts_total", NODES[3]), "does not export soracloud_guest_starts_total"),
        (replace("soracloud_hosting_state", NODES[2], 0, state="hosting"), "0 hosting states"),
        (replace("soracloud_hosting_state", NODES[2], 1, state="fenced"), "2 hosting states"),
        (replace("soracloud_failed_workloads", NODES[0], 2, kind="service"), "2 failed service workloads"),
        (replace("soracloud_last_clean_pass_timestamp_seconds", NODES[0], 0), "last clean pass of node1"),
        (
            replace("soracloud_last_clean_pass_timestamp_seconds", NODES[0], float("nan")),
            "last clean pass of node1",
        ),
        (lambda state: state["groups"].clear(), "is not loaded"),
        (lambda state: state["groups"][0].update(name="other"), "is not loaded"),
        (change_rule(query="vector(0)"), "differs from dashboards/alerts/soracloud_rules.yml"),
        (change_rule(duration=1), "differs from"),
        (change_rule(labels={"severity": "info"}), "differs from"),
        (change_rule(health="err"), "is not evaluated"),
        (change_rule(state="firing"), "is firing"),
        (change_rule(state="pending"), "is pending"),
    ],
)
def test_every_gap_fails(change, expected: str, capsys: pytest.CaptureFixture[str]) -> None:
    state = copy.deepcopy(deployment())
    change(state)
    with prometheus(state) as url:
        assert run(url) == 1
    assert expected in capsys.readouterr().err


def test_a_fenced_node_and_too_few_hosts_are_both_reported(capsys: pytest.CaptureFixture[str]) -> None:
    state = deployment()
    replace("soracloud_hosting_state", NODES[0], 0, state="hosting")(state)
    replace("soracloud_hosting_state", NODES[0], 1, state="fenced")(state)
    with prometheus(state) as url:
        assert run(url) == 1
        errors = capsys.readouterr().err
        assert "hosting on node1:8080 is fenced" in errors
        assert "3 nodes host guests, but 4 are required" in errors


@pytest.mark.parametrize(
    "answer",
    [{"status": 500}, {"raw": b"not JSON"}, {"raw": b"{}"}, {"raw": b'{"status":"success","data":[]}'}],
)
def test_an_unreadable_answer_is_an_error(answer: dict, capsys: pytest.CaptureFixture[str]) -> None:
    with prometheus({**deployment(), **answer}) as url:
        assert run(url) == 1
    assert "ERROR: " in capsys.readouterr().err


@pytest.mark.parametrize(
    "url", ["file:///etc/passwd", "127.0.0.1:9090", "http://user:secret@host", "http://host/?q=1"]
)
def test_unsafe_urls_are_refused_without_echoing_them(url: str, capsys: pytest.CaptureFixture[str]) -> None:
    assert run(url) == 1
    assert "secret" not in capsys.readouterr().err


def catalogued_metrics() -> set[str]:
    rows = (ROOT / "crates/iroha_telemetry/src/metrics/catalog_v2.tsv").read_text(encoding="utf-8")
    return {row.split("\t")[1] for row in rows.splitlines()[1:]}


def test_alerts_dashboard_and_checker_use_exported_metrics() -> None:
    dashboard = json.loads((ROOT / "dashboards/grafana/soracloud_hosting.json").read_text())
    expressions = [target["expr"] for panel in dashboard["panels"] for target in panel["targets"]]
    expressions += [rule.expression for rule in RULES.values()]
    expressions += MODULE.REQUIRED_SERIES
    used = {name for text in expressions for name in re.findall(r"\b(?:soracloud|torii)_\w+", text)}
    # Label values name Torii's error codes, not metrics.
    used -= {"soracloud_public_busy", "soracloud_public_"}
    assert used <= catalogued_metrics()
    exported = {name for name in catalogued_metrics() if name.startswith("soracloud_")}
    assert exported == set(MODULE.REQUIRED_SERIES)


def test_alerts_name_error_codes_that_torii_sends() -> None:
    source = (ROOT / "crates/iroha_torii/src/hosted_http.rs").read_text(encoding="utf-8")
    codes = {
        code
        for rule in RULES.values()
        for match in re.findall(r'error_code=~?"([^"]+)"', rule.expression)
        for code in match.split("|")
    }
    assert codes
    assert [code for code in sorted(codes) if f'"{code}"' not in source] == []


def test_the_small_rules_reader_agrees_with_yaml() -> None:
    yaml = pytest.importorskip("yaml")
    (group,) = yaml.safe_load(MODULE.RULES.read_text(encoding="utf-8"))["groups"]
    assert group["name"] == MODULE.RULE_GROUP
    assert RULES == {
        rule["alert"]: MODULE.Rule(rule["expr"], int(rule["for"][:-1]) * 60, rule["labels"]["severity"])
        for rule in group["rules"]
    }
    for text in ("groups: []\n", "  - alert: A\n    expr: up\n    for: 10s\n    severity: x\n"):
        with pytest.raises(MODULE.CheckError):
            MODULE.read_rules(text)


@pytest.mark.skipif(shutil.which("prometheus") is None, reason="needs a Prometheus server")
def test_a_real_server_with_the_real_rules_passes(tmp_path: Path) -> None:
    class Exporter(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            lines = []
            for name, samples in node_series("unused").items():
                for labels, value in samples if name != "up" else []:
                    own = ",".join(
                        f'{key}="{text}"' for key, text in labels.items() if key not in ("job", "instance")
                    )
                    lines.append(f"{name}{{{own}}} {value}\n")
            self.send_response(200)
            self.send_header("Content-Type", "text/plain; version=0.0.4")
            self.end_headers()
            self.wfile.write("".join(lines).encode())

        def log_message(self, *_args: object) -> None:
            pass

    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    with serve(Exporter) as first, serve(Exporter) as second:
        targets = [urllib.parse.urlsplit(url).netloc for url in (first, second)]
        config = tmp_path / "prometheus.yml"
        config.write_text(json.dumps({
            "global": {"scrape_interval": "1s", "evaluation_interval": "1s"},
            "rule_files": [str(MODULE.RULES)],
            "scrape_configs": [{"job_name": JOB, "static_configs": [{"targets": targets}]}],
        }))
        # The interval of the rule group is one minute, so a rule may still be unevaluated.
        fast = tmp_path / "rules.yml"
        fast.write_text(MODULE.RULES.read_text().replace("interval: 1m", "interval: 1s"))
        config.write_text(config.read_text().replace(str(MODULE.RULES), str(fast)))
        with (tmp_path / "server.log").open("w") as log:
            server = subprocess.Popen(
                [
                    "prometheus", f"--config.file={config}", f"--web.listen-address=127.0.0.1:{port}",
                    f"--storage.tsdb.path={tmp_path / 'data'}",
                ],
                stdout=log, stderr=log,
            )
        try:
            url = f"http://127.0.0.1:{port}"
            deadline = time.monotonic() + 60
            while run(url, "--hosts", "2") != 0:
                assert server.poll() is None, (tmp_path / "server.log").read_text()[-2000:]
                assert time.monotonic() < deadline, "the server never reported a healthy deployment"
                time.sleep(0.5)
            assert run(url, "--hosts", "3") == 1
        finally:
            server.terminate()
            server.wait(timeout=30)
