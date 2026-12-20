import importlib.util
import sys
from pathlib import Path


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
        "queue_retained_bytes": 4096,
        "queue_max_retained_bytes": 8192,
        "queue_saturated": True,
    }
    snapshot, delta = MODULE.extract_status_snapshot_with_delta(payload, 4)

    assert delta == 5
    assert snapshot["queue_saturated"] is True
    assert snapshot["queue_retained_bytes"] == 4096
    assert snapshot["queue_max_retained_bytes"] == 8192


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


def test_sharded_ping_uses_local_genesis_and_fee_payer(tmp_path, monkeypatch):
    import subprocess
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
    assert MODULE.main() == 0
    assert observed == {f"http://127.0.0.1:{8080 + i}/" for i in range(4)}
    assert list(tmp_path.glob("*.toml")) == [source]
