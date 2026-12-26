import importlib.util
import json
import subprocess
import sys
from pathlib import Path

import pytest


MODULE_PATH = Path(__file__).resolve().parents[1] / "tx_load.py"
SPEC = importlib.util.spec_from_file_location("tx_load", MODULE_PATH)
MODULE = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
sys.modules["tx_load"] = MODULE
SPEC.loader.exec_module(MODULE)


def test_parse_metric_value_sums_labeled_samples():
    text = "\n".join(
        [
            "# HELP sumeragi_global_work_inputs_total inputs per lane",
            "sumeragi_global_work_inputs_total{lane=\"1\"} 7",
            "sumeragi_global_work_inputs_total{lane=\"2\"} 9",
        ]
    )
    assert MODULE.parse_metric_value(text, "sumeragi_global_work_inputs_total") == 16.0


def test_parse_metric_value_reads_plain_metric():
    text = "sumeragi_global_work_block_inputs 42\n"
    assert MODULE.parse_metric_value(text, "sumeragi_global_work_block_inputs") == 42.0


def test_extract_status_snapshot_defaults():
    payload = {
        "blocks": "3",
        "blocks_non_empty": 2,
        "txs_approved": 11,
        "txs_rejected": 1,
        "queue_size": None,
    }
    snapshot = MODULE.extract_status_snapshot(payload)
    assert snapshot["blocks"] == 3
    assert snapshot["blocks_non_empty"] == 2
    assert snapshot["txs_approved"] == 11
    assert snapshot["txs_rejected"] == 1
    assert snapshot["queue_size"] == 0
    assert snapshot["queue_retained_bytes"] == 0
    assert snapshot["queue_max_retained_bytes"] == 0
    assert snapshot["queue_saturated"] is False


def test_extract_status_snapshot_reads_sumeragi_queue_bytes():
    payload = {
        "queue_size": 5,
        "sumeragi": {
            "tx_queue_retained_bytes": 1024,
            "tx_queue_max_retained_bytes": 2048,
            "tx_queue_saturated": True,
        },
    }
    snapshot = MODULE.extract_status_snapshot(payload)
    assert snapshot["queue_size"] == 5
    assert snapshot["queue_retained_bytes"] == 1024
    assert snapshot["queue_max_retained_bytes"] == 2048
    assert snapshot["queue_saturated"] is True


def test_extract_status_snapshot_with_delta_keeps_saturation_fields():
    payload = {
        "queue_size": 9,
        "sumeragi": {
            "tx_queue_retained_bytes": 4096,
            "tx_queue_max_retained_bytes": 8192,
            "tx_queue_saturated": True,
        },
    }
    snapshot, delta = MODULE.extract_status_snapshot_with_delta(payload, 4)

    assert delta == 5
    assert snapshot["queue_saturated"] is True
    assert snapshot["queue_retained_bytes"] == 4096
    assert snapshot["queue_max_retained_bytes"] == 8192


def test_status_does_not_take_queue_pressure_from_top_level_fields():
    snapshot = MODULE.extract_status_snapshot({
        "queue_retained_bytes": 99,
        "queue_max_retained_bytes": 99,
        "queue_saturated": True,
    })
    assert snapshot["queue_retained_bytes"] == 0
    assert snapshot["queue_max_retained_bytes"] == 0
    assert snapshot["queue_saturated"] is False


def test_normalize_torii_url_adds_trailing_slash():
    assert MODULE.normalize_torii_url("http://localhost:8080") == "http://localhost:8080/"
    assert MODULE.normalize_torii_url("http://localhost:8080/") == "http://localhost:8080/"


def test_split_even_distributes_remainder():
    assert MODULE.split_even(10, 3) == [4, 3, 3]
    assert MODULE.split_even(2, 4) == [1, 1, 0, 0]


def test_render_client_config_rewrites_torii_url():
    base = "\n".join(
        [
            'chain = "deadbeef"',
            'torii_url = "http://127.0.0.1:8080/"',
        ]
    )
    rendered = MODULE.render_client_config(base, "http://127.0.0.1:9090/")
    assert 'torii_url = "http://127.0.0.1:9090/"' in rendered


def test_render_client_config_inserts_when_missing():
    base = 'chain = "deadbeef"'
    rendered = MODULE.render_client_config(base, "http://127.0.0.1:9090/")
    assert 'torii_url = "http://127.0.0.1:9090/"' in rendered


def test_count_rate_limit_hits_counts_status():
    output = "status: 429\nToo Many Requests\nstatus: 429\n"
    assert MODULE.count_rate_limit_hits(output) == 3


def test_is_backpressure_output_detects_queue_full():
    output = (
        "status: 429 Too Many Requests\n"
        "reject code: PRTRY:QUEUE_FULL\n"
        "queue=saturated queued=1020/262144\n"
    )
    assert MODULE.is_backpressure_output(output) is True


def test_is_backpressure_output_ignores_unrelated_failure():
    assert MODULE.is_backpressure_output("Failed to decode transaction") is False


def test_torii_url_from_status_uses_host():
    assert (
        MODULE.torii_url_from_status("http://127.0.0.1:8080/status")
        == "http://127.0.0.1:8080/"
    )


def test_request_with_accept_sets_header():
    request = MODULE.request_with_accept("http://127.0.0.1:8080/status", "application/json")
    assert request.get_header("Accept") == "application/json"


def test_sharded_ping_uses_local_genesis_and_fee_payer(tmp_path, monkeypatch, capsys):
    import tomllib

    def offline(*args, **kwargs):
        raise OSError("no status in this offline test")

    def ping(command, **kwargs):
        assert command[3:7] == ["--fee-payer", "authority", "tx", "ping"]
        cfg = Path(command[2])
        assert cfg.stat().st_mode & 0o777 == 0o600
        client = tomllib.loads(cfg.read_text())
        assert (cfg.parent / client["network_id_file"]).read_text() == "network identity"
        observed.add(client["torii_url"])
        return subprocess.CompletedProcess(command, 0, "Submitted 1/1 ping transactions", "")

    observed = set()
    source = tmp_path / "client.toml"
    source.write_text('network_id_file = "genesis.expected_hash"\ntorii_url = "http://127.0.0.1:8080/"\n')
    (tmp_path / "genesis.expected_hash").write_text("network identity")
    monkeypatch.setattr(MODULE.urllib.request, "urlopen", offline)
    monkeypatch.setattr(MODULE.subprocess, "run", ping)
    monkeypatch.setattr(sys, "argv", ["tx_load.py", "--client-config", str(source),
                                      "--peer-count", "4", "--count", "4"])
    # Every submission succeeded, but nothing could be read back.
    assert MODULE.main() == 1
    assert "load run failed: /status was not readable" in capsys.readouterr().out
    assert observed == {f"http://127.0.0.1:{8080 + i}/" for i in range(4)}
    assert list(tmp_path.glob("*.toml")) == [source]


BASELINE = {"blocks_non_empty": 5, "txs_approved": 100, "txs_rejected": 2, "queue_size": 1}


def sample(ts, blocks, inputs, **status):
    return {"ts": ts, "block_inputs": inputs, "status": {**BASELINE, "blocks_non_empty": blocks, **status}}


def test_committed_estimate_uses_the_measured_block_inputs():
    estimate = MODULE.estimate_committed(
        [sample(1.0, 5, 9.0), sample(2.0, 7, 20.0), sample(3.0, 7, 20.0), sample(4.0, 8, 3.0)],
        BASELINE, 10_000)
    assert (estimate.txs, estimate.new_blocks, estimate.assumed_blocks) == (43, 3, 0)
    assert (estimate.first_block_ts, estimate.last_block_ts) == (2.0, 4.0)
    assert "ASSUMED" not in estimate.basis(10_000)


def test_committed_estimate_counts_the_blocks_it_assumed():
    estimate = MODULE.estimate_committed(
        [sample(1.0, 6, 20.0), sample(2.0, 8, None)], BASELINE, 10_000)
    assert (estimate.txs, estimate.new_blocks, estimate.assumed_blocks) == (20_020, 3, 2)
    assert estimate.basis(10_000).startswith(
        "ASSUMED, not measured: 2 of 3 new blocks counted as --block-max 10000 inputs")


@pytest.mark.parametrize("ts, status, drained", [
    (9.0, {"txs_approved": 101}, False),  # taken before the last submission
    (11.0, {}, False),  # nothing processed yet
    (11.0, {"txs_approved": 104, "queue_size": 2}, False),
    (11.0, {"txs_approved": 101}, False),  # an empty queue with three transactions missing
    (11.0, {"txs_approved": 102, "txs_rejected": 3}, False),
    (11.0, {"txs_approved": 104}, True),
    (11.0, {"txs_approved": 103, "txs_rejected": 3}, True),
    (11.0, {"txs_rejected": 6}, True),
])
def test_drain_needs_a_later_sample_with_every_submission_processed(ts, status, drained):
    assert MODULE.has_drained(sample(ts, 6, None, **status), BASELINE, 10.0, 4) is drained


def test_a_load_that_submitted_nothing_has_not_drained():
    assert not MODULE.has_drained(sample(11.0, 5, None), BASELINE, 10.0, 0)


class FakeNode:
    """Answers /status and /metrics; `load` is the status once the CLI has submitted."""

    def __init__(self, load, metrics, ping):
        self.load, self.metrics, self.ping_result, self.submitted = load, metrics, ping, False

    def urlopen(self, request, timeout):
        if request.full_url.endswith("/metrics"):
            if self.metrics is None:
                raise OSError("operator endpoint")
            return self.reply(self.metrics)
        return self.reply(json.dumps({**BASELINE, **(self.load if self.submitted else {})}))

    @staticmethod
    def reply(text):
        class Reply:
            def __enter__(self):
                return self

            def __exit__(self, *_):
                return False

            def read(self):
                return text.encode()

        return Reply()

    def ping(self, command, **_kwargs):
        self.submitted = True
        return subprocess.CompletedProcess(command, *self.ping_result)


ALL_SUBMITTED = (0, "Submitted 4/4 ping transactions", "")


def run_load(tmp_path, monkeypatch, load, metrics="sumeragi_global_work_block_inputs 4\n",
             ping=ALL_SUBMITTED, count=4):
    node = FakeNode(load, metrics, ping)
    source = tmp_path / "client.toml"
    source.write_text('torii_url = "http://127.0.0.1:8080/"\n')
    monkeypatch.setattr(MODULE.urllib.request, "urlopen", node.urlopen)
    monkeypatch.setattr(MODULE.subprocess, "run", node.ping)
    monkeypatch.setattr(sys, "argv", [
        "tx_load.py", "--client-config", str(source), "--count", str(count),
        "--poll-interval", "0.01", "--drain-timeout", "0.3"])
    return MODULE.main()


def test_fully_approved_load_succeeds(tmp_path, monkeypatch, capsys):
    load = {"blocks_non_empty": 6, "txs_approved": 104}
    assert run_load(tmp_path, monkeypatch, load) == 0
    output = capsys.readouterr().out
    assert "- admitted: 4 tx" in output
    assert "- rejected: 0 tx" in output
    assert "- committed estimate: 4 tx" in output
    assert "ASSUMED" not in output
    assert "load run failed" not in output


def test_processed_load_with_a_rejection_reports_it_and_fails(tmp_path, monkeypatch, capsys):
    load = {"blocks_non_empty": 6, "txs_approved": 103, "txs_rejected": 3}
    assert run_load(tmp_path, monkeypatch, load) == 1
    output = capsys.readouterr().out
    assert "- admitted: 3 tx" in output
    assert "- rejected: 1 tx" in output
    assert ("load run failed: 1 of 4 requested transactions were not approved in a block "
            "(submitted 4, rejected 1)") in output


def test_one_approved_transaction_of_ten_thousand_fails(tmp_path, monkeypatch, capsys):
    load = {"blocks_non_empty": 6, "txs_approved": 101}
    ping = (0, "Submitted 10000/10000 ping transactions", "")
    assert run_load(tmp_path, monkeypatch, load, ping=ping, count=10_000) == 1
    output = capsys.readouterr().out
    assert "the load was not processed within --drain-timeout" in output
    assert "9999 of 10000 requested transactions were not approved in a block" in output


def test_load_the_full_queue_refused_in_part_fails(tmp_path, monkeypatch, capsys):
    load = {"blocks_non_empty": 6, "txs_approved": 103}
    ping = (1, "Submitted 3/4 ping transactions", "status: 429 PRTRY:QUEUE_FULL")
    assert run_load(tmp_path, monkeypatch, load, ping=ping) == MODULE.QUEUE_REFUSED_EXIT_CODE != 0
    output = capsys.readouterr().out
    assert ("load run failed: 1 of 4 requested transactions were not approved in a block "
            "(submitted 3, rejected 0)") in output
    assert "the queues refused all 1 missing transactions" in output


@pytest.mark.parametrize("load, ping", [
    # One transaction that the queue accepted was rejected, and one was lost.
    ({"txs_approved": 102, "txs_rejected": 3}, (1, "Submitted 3/4 ping transactions", "PRTRY:QUEUE_FULL")),
    ({"txs_approved": 102}, (1, "Submitted 3/4 ping transactions", "PRTRY:QUEUE_FULL")),
    # The CLI failed for another reason, or reported success for a short load.
    ({"txs_approved": 103}, (1, "Submitted 3/4 ping transactions", "connection refused")),
    ({"txs_approved": 103}, (0, "Submitted 3/4 ping transactions", "")),
])
def test_a_shortfall_with_another_cause_is_no_queue_refusal(tmp_path, monkeypatch, load, ping):
    load = {"blocks_non_empty": 6, **load}
    assert run_load(tmp_path, monkeypatch, load, ping=ping) == 1


def test_missing_metrics_mark_the_estimate_as_assumed(tmp_path, monkeypatch, capsys):
    load = {"blocks_non_empty": 6, "txs_approved": 104}
    assert run_load(tmp_path, monkeypatch, load, metrics=None) == 0
    output = capsys.readouterr().out
    assert "- committed estimate: 10000 tx" in output
    assert "ASSUMED, not measured: 1 of 1 new blocks" in output


@pytest.mark.parametrize("load, reason", [
    ({"queue_size": 5, "txs_approved": 101, "blocks_non_empty": 6}, "not processed within --drain-timeout 0.3s"),
    ({}, "4 of 4 requested transactions were not approved in a block (submitted 4, rejected 0)"),
    ({"txs_rejected": 6, "blocks_non_empty": 6},
     "4 of 4 requested transactions were not approved in a block (submitted 4, rejected 4)"),
])
def test_unprocessed_or_uncommitted_load_fails(tmp_path, monkeypatch, capsys, load, reason):
    assert run_load(tmp_path, monkeypatch, load) == 1
    assert reason in capsys.readouterr().out
