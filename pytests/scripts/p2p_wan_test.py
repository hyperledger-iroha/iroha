"""Unprivileged checks of the four-peer WAN benchmark and its local TCP relay."""

import csv
import errno
import socket
from contextlib import ExitStack, nullcontext
from unittest.mock import Mock

import pytest

from scripts import p2p_wan as wan


@pytest.mark.parametrize(
    "profile,options",
    [
        ("near", "delay 1ms rate 1000mbit"),
        ("delay", "delay 40ms rate 100mbit"),
        ("jitter", "delay 40ms 4ms rate 100mbit"),
        ("loss", "delay 40ms 4ms loss 0.2% rate 100mbit"),
        ("capped", "delay 40ms rate 20mbit"),
        ("regional", "delay 40ms 4ms loss 0.2% rate 20mbit"),
        ("long", "delay 80ms 8ms loss 0.5% rate 10mbit"),
    ],
)
def test_each_link_direction_has_its_own_seed_and_rate(profile, options):
    commands = list(wan.shape_commands(profile, 101))
    assert commands[0] == "ip link set lo mtu 1500 gso_max_segs 1 up".split()
    assert commands[1] == "ethtool -K lo tso off gso off gro off".split()
    assert commands[2][-2:] == ["bands", "13"]
    queues = [cmd for cmd in commands if "netem" in cmd]
    filters = [cmd for cmd in commands if cmd[:2] == ["tc", "filter"]]
    assert len(queues) == len(filters) == 12
    for i, (queue, rule) in enumerate(zip(queues, filters), start=1):
        band = f"1:{i:x}"
        assert queue[queue.index("parent") + 1] == band
        expected = [*options.split(), "seed", str(101 * 16 + i)]
        assert queue[queue.index("netem") + 1 :] == expected
        assert rule[-4:] == ["src", f"127.0.0.{i}/32", "flowid", band]


def qdisc_output(byte_counts):
    # The aggregate prio queue must not be counted a second time.
    root = "qdisc prio 1: root bands 13\n Sent 90000 bytes 780 pkt (dropped 66, ...)\n"
    return root + "".join(
        f"qdisc netem {i+11}: parent 1:{i+1:x} limit 1000 delay 40ms\n"
        f" Sent {size} bytes {i+10} pkt (dropped {i}, overlimits 0 requeues 0)\n"
        for i, size in enumerate(byte_counts)
    )


@pytest.mark.parametrize("line", ["mtu 1500", "gso_max_segs 10", "gso_max_segs 65535"])
def test_bridge_rejects_aggregated_tcp_segments_before_connecting(monkeypatch, line):
    monkeypatch.setattr(wan.os, "unshare", Mock(), raising=False)
    monkeypatch.setattr(wan.os, "CLONE_NEWNET", 123, raising=False)
    monkeypatch.setattr(wan.socket, "create_server", Mock())
    connect = Mock()
    monkeypatch.setattr(wan.socket, "create_connection", connect)
    monkeypatch.setattr(wan.subprocess, "run", Mock())
    monkeypatch.setattr(wan.subprocess, "check_output", Mock(return_value=line))
    with pytest.raises(RuntimeError, match="one TCP segment"):
        wan.bridge("regional", 102)
    connect.assert_not_called()


def test_protocol_stats_isolates_named_counters_and_rejects_mismatched_columns():
    text = "Ip: A B\nIp: 5 1\nTcp: B A\nTcp: 32 4\n"
    assert wan.protocol_stats(text, "Tcp") == {"B": 32, "A": 4}
    for invalid in ["", "Tcp: A B\nTcp: 1", "Tcp: A\nTcp: nan", "Tcp: A\nTcp: 1 3"]:
        with pytest.raises(ValueError):
            wan.protocol_stats(invalid, "Tcp")


def test_link_stats_counts_both_directions_and_reads_tcp_retransmits(monkeypatch):
    qdisc = Mock(return_value=qdisc_output([1024] * 12))
    monkeypatch.setattr(wan.subprocess, "check_output", qdisc)
    proc = Mock()
    proc.return_value.read_text.side_effect = [
        "Ip: Forwarding OutRequests\nIp: 1 258\n"
        "Tcp: InSegs RetransSegs OutSegs\nTcp: 1200 23 2100\n",
        "TcpExt: TCPTimeouts TCPLossProbes\nTcpExt: 2 14\n",
    ]
    monkeypatch.setattr(wan, "Path", proc)
    assert wan.link_stats() == (12288, 186, 66, 23, 258, 2, 14)
    qdisc.assert_called_once_with(["tc", "-s", "qdisc", "show", "dev", "lo"], text=True)
    assert [call.args[0] for call in proc.call_args_list] == ["/proc/net/snmp", "/proc/net/netstat"]


@pytest.mark.parametrize("sizes", [[2048] * 11, [2048] * 13, [2048] * 11 + [1023]])
def test_link_stats_rejects_missing_extra_or_inactive_direction(monkeypatch, sizes):
    output = Mock(return_value=qdisc_output(sizes))
    monkeypatch.setattr(wan.subprocess, "check_output", output)
    with pytest.raises(RuntimeError, match="inactive network emulator"):
        wan.link_stats()


def test_relay_counters_preserve_measured_values():
    line = "83.041 12288 12 0 3 14 0 1\n"
    assert wan.relay_counters(line) == line.split()


@pytest.mark.parametrize("line", [
    "", "80 12288 12 0", "81 12288 12 0 0 0 0 0 0", "nan 12288 12 0 0 12 0 0",
    "0 12288 12 0 0 12 0 0", "85 12287 12 0 0 12 0 0", "85 15001 10 0 0 12 0 0",
    "83 12288 12 -1 0 12 0 0", "82 12288 12 0 missing 12 0 0", "83 12288 12 2 0 13 0 0",
])
def test_relay_counters_reject_missing_or_impossible_measurements(line):
    with pytest.raises(ValueError, match="invalid relay"):
        wan.relay_counters(line)


SINGLE = "wan phase=single batch=0 messages=12 bytes=3072 elapsed_ns=123"
QUEUED = "wan phase=queued batch=0 messages=96 bytes=24576 elapsed_ns=456"
DIGEST = "ab" * 32


def test_batches_preserves_order_and_ignores_test_harness_output():
    output = "\n".join(
        [
            "running 1 test",
            SINGLE,
            SINGLE.replace("batch=0", "batch=1"),
            QUEUED,
            QUEUED.replace("batch=0", "batch=1"),
            "test result: ok.",
        ]
    )
    assert list(wan.batches(output, 2, 256)) == [
        ("single", 0, 12, 3072, 123),
        ("single", 1, 12, 3072, 123),
        ("queued", 0, 96, 24576, 456),
        ("queued", 1, 96, 24576, 456),
    ]


@pytest.mark.parametrize("limits", ["tight", "core"])
def test_loopback_runs_the_same_mesh_without_relay_or_synthetic_counters(monkeypatch, capsys, limits):
    summary = (f"wan limits={limits}\nwan workload=opaque transactions=0 transaction_bytes=0 "
               f"workload_digest={DIGEST}")
    run = Mock(return_value=f"{summary}\n{SINGLE}\n{QUEUED}\n")
    monkeypatch.setattr(wan.subprocess, "check_output", run)
    monkeypatch.setattr(wan.subprocess, "Popen", Mock(side_effect=AssertionError("relay")))
    monkeypatch.setenv("IROHA_WAN_CONTROL_PORT", "1")
    monkeypatch.setenv("IROHA_WAN_SINGLE_ONLY", "1")
    monkeypatch.setattr(wan.sys, "argv", [
        "p2p_wan.py", "first", "second", "--profiles", "loopback", "--samples", "1",
        "--pairs", "2", "--workload", "opaque", "--payload", "256", "--limits", limits, "--summary",
    ])
    wan.main()
    output = capsys.readouterr()
    assert "loopback queued" in output.err and "link traffic" not in output.err
    rows = list(csv.DictReader(output.out.splitlines()))
    assert len(rows) == 8
    assert [r["binary"] for r in rows[::2]] == ["first", "second", "second", "first"]
    for row in rows:
        assert row["limits"] == limits
        assert row["profile"] == "loopback" and row["workload_digest"] == DIGEST
        for key in wan.COUNTERS:
            assert row[key] == ""
    for call in run.call_args_list:
        assert call.args[0][1:] == ["four_peer_tls_wan", "--ignored", "--nocapture"]
        env = call.kwargs["env"]
        assert "IROHA_WAN_CONTROL_PORT" not in env
        assert "IROHA_WAN_SINGLE_ONLY" not in env
        assert env["IROHA_WAN_PAYLOAD_BYTES"] == "256"
        assert env["IROHA_WAN_LIMITS"] == limits


@pytest.mark.parametrize("line", ["", "wan limits=tight", "wan limits=core\nwan limits=core"])
def test_incorrect_reported_limits_fail_before_recording_pairs(monkeypatch, capsys, line):
    monkeypatch.setattr(wan.subprocess, "check_output", Mock(return_value=line))
    monkeypatch.setattr(wan.sys, "argv", [
        "p2p_wan.py", "first", "second", "--profiles", "loopback", "--limits", "core",
    ])
    with pytest.raises(ValueError, match="WAN limits"):
        wan.main()
    assert len(capsys.readouterr().out.splitlines()) == 1


@pytest.mark.parametrize("announcement", [b"", b"0\n", b"none\n", b"65536\n"])
def test_missing_or_invalid_relay_port_fails_before_dial(monkeypatch, announcement):
    relay = Mock()
    relay.stdout.readline.return_value = announcement
    monkeypatch.setattr(wan.subprocess, "Popen", Mock(return_value=nullcontext(relay)))
    monkeypatch.setattr(wan.sys, "argv", ["p2p_wan.py", "binary", "--profiles", "regional"])
    with pytest.raises(RuntimeError, match="WAN relay did not announce"):
        wan.main()


@pytest.mark.parametrize("status", [None, 101])
def test_registration_timeout_preserves_early_failure_without_waiting_on_live_child(status):
    ctl = Mock()
    ctl.accept.side_effect = TimeoutError()
    child = Mock(returncode=status)
    child.poll.return_value = status
    child.communicate.return_value = ("peer failed to start", None)
    with ExitStack() as stack, pytest.raises(RuntimeError, match="WAN registration timeout") as err:
        wan.register(ctl, [], stack, child)
    assert str(wan.LINKS) in str(err.value)
    if status is None:
        child.communicate.assert_not_called()
    else:
        assert "peer process exited with 101\npeer failed to start" in str(err.value)


@pytest.mark.parametrize(
    "lines",
    [
        [SINGLE],
        [SINGLE, QUEUED, QUEUED],
        [QUEUED, SINGLE],
        [SINGLE, QUEUED.replace("batch=0", "batch=1")],
        [SINGLE.replace("messages=12", "messages=11"), QUEUED],
        [SINGLE, QUEUED.replace("bytes=24576", "bytes=24575")],
        [SINGLE, QUEUED.replace("elapsed_ns=456", "elapsed_ns=0")],
        [SINGLE, QUEUED + "ms"],
        [SINGLE, QUEUED, "wan phase=queued batch="],
    ],
)
def test_batches_rejects_incomplete_or_inconsistent_measurements(lines):
    with pytest.raises(ValueError):
        list(wan.batches("\n".join(lines), 1, 256))


def test_single_only_keeps_complete_sequences_and_rejects_unexpected_queued_rows(monkeypatch, capsys):
    summary = ("wan limits=tight\nwan workload=opaque transactions=0 transaction_bytes=0 "
               f"workload_digest={DIGEST}")
    run = Mock(return_value=f"{summary}\n{SINGLE}\n")
    monkeypatch.setattr(wan.subprocess, "check_output", run)
    monkeypatch.setattr(wan.sys, "argv", [
        "p2p_wan.py", "first", "second", "--profiles", "loopback", "--samples", "1",
        "--workload", "opaque", "--payload", "256", "--single-only", "--summary",
    ])
    wan.main()
    output = capsys.readouterr()
    assert [r["phase"] for r in csv.DictReader(output.out.splitlines())] == ["single", "single"]
    assert "loopback single" in output.err and "queued" not in output.err
    assert all(call.kwargs["env"]["IROHA_WAN_SINGLE_ONLY"] == "1" for call in run.call_args_list)
    with pytest.raises(ValueError, match="missing or duplicated"):
        list(wan.batches(f"{SINGLE}\n{QUEUED}", 1, 256, single_only=True))
    with pytest.raises(ValueError, match="missing or duplicated"):
        list(wan.batches(SINGLE, 2, 256, single_only=True))


def test_batch_latencies_require_enough_samples_for_each_percentile():
    before = [i * 10**6 for i in range(1, 101)]
    after = list(reversed([2 * n for n in before]))
    assert "p95" not in wan.latency_summary(before[:19], after[:19])
    short = wan.latency_summary(before[:20], after[:20])
    assert "p95 19.05 -> 198.10 ms" in short and "p99" not in short
    assert wan.latency_summary(before, after) == (
        "100 batches per build, median 50.50 -> 101.00 ms, p95 95.05 -> 190.10 ms, "
        "p99 99.01 -> 198.02 ms, max 100.00 -> 200.00 ms"
    )


def test_summary_uses_ratio_of_totals_and_resamples_whole_pairs():
    second = 10**9
    assert wan.paired_summary([(second, 2 * second)], 3) == (
        "3.000 -> 1.500 MiB/s (-50.0%), 0/1 faster pairs"
    )
    # The mean of the individual ratios is 1.25. Total time is unchanged.
    assert wan.paired_summary([(second, 2 * second), (2 * second, second)], 3) == (
        "2.000 -> 2.000 MiB/s (+0.0%), 1/2 faster pairs, "
        "95% paired bootstrap interval [-50.0%, +100.0%]"
    )


def test_link_summary_counts_each_mesh_once_including_retransmissions():
    before = [["86", "1048576", "1200", "2", "3", "1202", "1", "2"],
              ["92", "3145728", "4500", "6", "9", "4506", "2", "3"]]
    after = [["79", "1048576", "1034", "1", "2", "1035", "0", "1"],
             ["84", "1048576", "1088", "3", "2", "1091", "1", "1"]]
    assert wan.link_summary(before, after) == (
        "median probe RTT 85.0 ms, link traffic 4.00 -> 2.00 MiB (-50.0%), "
        "drops 8 -> 4, observed loss 0.140% -> 0.188%, "
        "TCP retransmissions 12 -> 4, timeouts 3 -> 1, loss probes 5 -> 2"
    )


def test_summary_keeps_profiles_phases_and_alternating_order_separate(monkeypatch, capsys):
    def measure(binary, profile, seed, args):
        summary = ("opaque", 0, 0, DIGEST)
        elapsed = 10**9 if binary.name == "before" else 5 * 10**8
        if profile == "long":
            elapsed *= 2
        # Swapping the order between pairs must not swap the comparison.
        rows = [(phase, i, n, n * args.payload, elapsed if phase == "queued" else 10**9)
                for phase, n in wan.PHASE_MESSAGES.items() for i in range(args.samples)]
        return rows, [80, 12288, 12, 1 if binary.name == "before" else 2, 3, 14, 0, 2], summary

    monkeypatch.setattr(wan, "measure", measure)
    monkeypatch.setattr(wan.sys, "argv", [
        "p2p_wan.py", "before", "after", "--profiles", "regional", "long",
        "--summary", "--pairs", "2", "--samples", "3", "--workload", "opaque",
    ])
    wan.main()
    output = capsys.readouterr()
    assert len(list(csv.DictReader(output.out.splitlines()))) == 48
    assert output.err.startswith("before -> after\n")
    assert output.err.count("drops 2 -> 4, observed loss 7.692% -> 14.286%") == 2
    assert output.err.count("TCP retransmissions 6 -> 6, timeouts 0 -> 0, loss probes 4 -> 4") == 2
    assert "regional single 0.750 -> 0.750 MiB/s (+0.0%)" in output.err
    assert "regional queued 6.000 -> 12.000 MiB/s (+100.0%), 2/2 faster pairs" in output.err
    assert "long queued 3.000 -> 6.000 MiB/s (+100.0%), 2/2 faster pairs" in output.err
    assert "long queued 6 batches per build, median 2000.00 -> 1000.00 ms" in output.err
    assert "regional single 6 batches per build, median 1000.00 -> 1000.00 ms" in output.err


def test_summary_requires_a_comparison(monkeypatch, capsys):
    monkeypatch.setattr(wan.sys, "argv", ["p2p_wan.py", "one", "--summary"])
    with pytest.raises(SystemExit) as exc:
        wan.main()
    assert exc.value.code == 2
    assert "--summary requires two binaries" in capsys.readouterr().err


@pytest.mark.parametrize(
    "workload,payload,count,size",
    [
        ("transactions", 65536, 64, 65528),
        ("transactions", 262144, 512, 260000),
        ("transactions", 8, 0, 0),
        ("opaque", 65536, 0, 0),
        ("pattern", 65536, 0, 0),
    ],
)
def test_workload_summary_reports_only_complete_transaction_bytes(workload, payload, count, size):
    line = (f"wan workload={workload} transactions={count} transaction_bytes={size} "
            f"workload_digest={DIGEST}")
    output = f"test mesh ... {line}\n{SINGLE}\n{QUEUED}\n"
    assert wan.workload_stats(output, workload, payload) == (workload, count, size, DIGEST)


@pytest.mark.parametrize(
    "count,size",
    [(0, 0), (0, 1024), (1, 0), (1, 4089), (513, 4088), (8, 7), (-1, 1)],
)
def test_invalid_transaction_summary_fails(count, size):
    line = (f"wan workload=transactions transactions={count} transaction_bytes={size} "
            f"workload_digest={DIGEST}")
    with pytest.raises(ValueError):
        wan.workload_stats(line, "transactions", 4096)


def test_workload_must_match_once_and_synthetic_data_contains_no_transactions():
    line = f"wan workload=opaque transactions=0 transaction_bytes=0 workload_digest={DIGEST}"
    for output in [
        "",
        f"{line}\n{line}",
        line.replace("opaque", "pattern"),
        line.split(" workload_digest=")[0],
        line[:-1],
        line + "0",
        line[:-1] + "g",
        f"wan workload=opaque transactions=1 transaction_bytes=500 workload_digest={DIGEST}",
    ]:
        with pytest.raises(ValueError):
            wan.workload_stats(output, "opaque", 4096)


@pytest.mark.parametrize("workload", ["transactions", "opaque", "pattern"])
def test_cli_records_per_message_workload_after_existing_columns(monkeypatch, capsys, workload):
    def measure(binary, profile, seed, args):
        assert args.workload == workload
        count, size = (12, 12345) if workload == "transactions" else (0, 0)
        counters = list(range(1, len(wan.COUNTERS) + 1))
        return [("single", 0, 12, 786432, 100)], counters, (workload, count, size, DIGEST)

    argv = ["p2p_wan.py", "binary", "--profiles", "near"]
    if workload != "transactions":
        argv.extend(["--workload", workload])
    monkeypatch.setattr(wan.sys, "argv", argv)
    monkeypatch.setattr(wan, "measure", measure)
    wan.main()
    header, row = csv.reader(capsys.readouterr().out.splitlines())
    assert header[10:-4] == list(wan.COUNTERS)
    assert header[-4:] == ["workload", "transactions", "transaction_bytes", "workload_digest"]
    expected = ["12", "12345"] if workload == "transactions" else ["0", "0"]
    assert row[10:-4] == [str(i) for i in range(1, len(wan.COUNTERS) + 1)]
    assert row[-4:] == [workload, *expected, DIGEST]


@pytest.mark.parametrize(
    "args", [["before/mod", "after/mod"], ["mod", "--profiles", "near", "near"]]
)
def test_cli_rejects_ambiguous_labels_before_starting_relay(monkeypatch, capsys, args):
    measure = Mock()
    monkeypatch.setattr(wan.sys, "argv", ["p2p_wan.py", *args])
    monkeypatch.setattr(wan, "measure", measure)
    with pytest.raises(SystemExit) as exc:
        wan.main()
    assert exc.value.code == 2
    assert "must be distinct" in capsys.readouterr().err
    measure.assert_not_called()


@pytest.mark.parametrize(
    "changed", [(11, 12345, DIGEST), (12, 12346, DIGEST), (12, 12345, "cd" * 32)]
)
def test_cli_rejects_mismatched_templates_without_recording_partial_pair(monkeypatch, capsys, changed):
    def measure(binary, profile, seed, args):
        metadata = (12, 12345, DIGEST) if binary.name == "before" else changed
        return [("single", 0, 12, 786432, 100)], [1, 2, 3, 4, 5], ("transactions", *metadata)

    monkeypatch.setattr(wan.sys, "argv", ["p2p_wan.py", "before", "after", "--profiles", "near"])
    monkeypatch.setattr(wan, "measure", measure)
    with pytest.raises(SystemExit) as exc:
        wan.main()
    assert exc.value.code == 2
    output = capsys.readouterr()
    assert "mismatched workload template" in output.err
    assert len(output.out.splitlines()) == 1  # CSV header only


@pytest.mark.parametrize("closed", ["source", "target"])
def test_pump_handles_controller_socket_close_during_teardown(closed):
    sender, source = socket.socketpair()
    target, receiver = socket.socketpair()
    with sender, source, target, receiver:
        receiver.settimeout(1)
        sender.sendall(b"last bytes")
        sender.shutdown(socket.SHUT_WR)
        (source if closed == "source" else target).close()
        wan.pump(source, target)
        assert receiver.recv(1) == b""


@pytest.mark.parametrize("code", [errno.EBADF, errno.EIO])
def test_pump_propagates_unexpected_io_errors_on_live_sockets(code):
    source, target = Mock(), Mock()
    source.recv.side_effect = OSError(code, "unexpected relay error")
    with pytest.raises(OSError) as exc:
        wan.pump(source, target)
    assert exc.value.errno == code
    target.shutdown.assert_called_once_with(socket.SHUT_WR)


def test_route_forwards_binary_payload_and_preserves_reply_after_half_close():
    with ExitStack() as stack:

        def listen():
            server = stack.enter_context(socket.create_server((wan.LOCAL, 0)))
            server.settimeout(5)
            return server

        def connect(server):
            sock = socket.create_connection(server.getsockname(), timeout=5)
            return stack.enter_context(sock)

        dial, link, listener = listen(), listen(), listen()
        source = connect(dial)
        left = connect(link)
        right = stack.enter_context(link.accept()[0])
        wan.route(dial, listener.getsockname()[1], left, right)
        target = stack.enter_context(listener.accept()[0])
        target.settimeout(5)
        for sender, receiver, data in [
            (source, target, bytes(range(256)) * 257),
            (target, source, b"reply\x00\xff"),
        ]:
            sender.sendall(data)
            sender.shutdown(socket.SHUT_WR)
            with receiver.makefile("rb") as stream:
                assert stream.read() == data
