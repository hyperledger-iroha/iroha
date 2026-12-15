#!/usr/bin/env python3
"""Run the opt-in four-peer TLS benchmark over six isolated Linux TCP links.

Only the relay uses network administration privileges, inside a fresh network
namespace. A Lima guest can host the relay for a native macOS test binary.
The runner sets IROHA_WAN_WORKLOAD for the test and checks that all meshes
use the same template digest, transaction count and encoded byte count.
"""

import argparse
import csv
import errno
import itertools
import os
from pathlib import Path
import random
import re
import socket
import statistics
import subprocess
import sys
import threading
import time
from contextlib import ExitStack


# One-way delay and uniform jitter (ms), loss (% per packet), Mbit/s per direction.
PROFILES = {
    "near": (1, 0, 0, 1000),
    "delay": (40, 0, 0, 100),
    "jitter": (40, 4, 0, 100),
    "loss": (40, 4, 0.2, 100),
    "capped": (40, 0, 0, 20),
    "regional": (40, 4, 0.2, 20),
    "long": (80, 8, 0.5, 10),
}
LINKS = list(itertools.combinations(range(4), 2))
LOCAL = "127.0.0.1"
PHASE_MESSAGES = {"single": 12, "queued": 96}
COUNTERS = ("probe_rtt_ms", "link_bytes", "packets", "drops", "retransmissions",
            "ip_requests", "tcp_timeouts", "tcp_loss_probes")


def shape_commands(profile, seed):
    """Route each source IP to its own seeded full-duplex link direction."""
    delay, jitter, loss, rate = PROFILES[profile]
    # Disabling offload alone still lets TCP hand netem multi-segment
    # buffers. A single loss decision must affect at most one MTU segment.
    yield ["ip", "link", "set", "lo", "mtu", "1500", "gso_max_segs", "1", "up"]
    yield ["ethtool", "-K", "lo", "tso", "off", "gso", "off", "gro", "off"]
    yield ["tc", "qdisc", "add", "dev", "lo", "root", "handle", "1:", "prio", "bands", "13"]
    for i in range(1, 13):
        band = f"1:{i:x}"
        options = ["delay", f"{delay}ms"]
        if jitter:
            options += [f"{jitter}ms"]
        if loss:
            options += ["loss", f"{loss}%"]
        yield [
            "tc", "qdisc", "add", "dev", "lo", "parent", band, "handle", f"{i + 10}:",
            "netem", *options, "rate", f"{rate}mbit", "seed", str(seed * 16 + i),
        ]
        yield [
            "tc", "filter", "add", "dev", "lo", "parent", "1:", "protocol", "ip",
            "prio", "1", "u32", "match", "ip", "src", f"127.0.0.{i}/32", "flowid", band,
        ]


def pump(source, target):
    """Copy opaque TLS bytes. Each half closes only after forwarding its last byte."""
    try:
        while data := source.recv(65536):
            target.sendall(data)
    except ConnectionError:
        pass
    except OSError as exc:
        # The controller owns the relay sockets. After the peer process
        # exits, its ExitStack can close one while this thread drains EOF.
        if exc.errno != errno.EBADF or (source.fileno() != -1 and target.fileno() != -1):
            raise
    finally:
        try:
            target.shutdown(socket.SHUT_WR)
        except OSError:
            pass


def splice(left, right):
    for sock in (left, right):
        sock.settimeout(None)
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    for a, b in ((left, right), (right, left)):
        threading.Thread(target=pump, args=(a, b), daemon=True).start()


def protocol_stats(text, protocol):
    """Read one named header/value pair from the network namespace's procfs."""
    names, values = (line.split() for line in text.splitlines()
                     if line.startswith(protocol + ":"))
    return dict(zip(names[1:], map(int, values[1:]), strict=True))


def link_stats():
    """Reject any unshaped leg, including a test that silently dialled directly."""
    qdisc = subprocess.check_output(["tc", "-s", "qdisc", "show", "dev", "lo"], text=True)
    stats = re.findall(r"qdisc netem .*?\n\s*Sent (\d+) bytes (\d+) pkt \(dropped (\d+)", qdisc)
    if len(stats) != 12 or any(int(b) < 1024 for b, _, _ in stats):
        raise RuntimeError(f"inactive network emulator\n{qdisc}")
    snmp = Path("/proc/net/snmp").read_text()
    ip = protocol_stats(snmp, "Ip")
    tcp = protocol_stats(snmp, "Tcp")
    ext = protocol_stats(Path("/proc/net/netstat").read_text(), "TcpExt")
    return (*[sum(map(int, items)) for items in zip(*stats)], tcp["RetransSegs"],
            ip["OutRequests"], ext["TCPTimeouts"], ext["TCPLossProbes"])


def bridge(profile, seed):
    """The parent listener stays outside the private namespace. New TCP sockets use it."""
    outer = socket.create_server((LOCAL, 0))
    outer.settimeout(30)
    os.unshare(os.CLONE_NEWNET)
    for cmd in shape_commands(profile, seed):
        subprocess.run(cmd, check=True)
    device = subprocess.check_output(["ip", "-d", "link", "show", "dev", "lo"], text=True)
    if not re.search(r"\bgso_max_segs 1\b", device):
        raise RuntimeError("relay requires one TCP segment per loss decision")
    # Each label owns one side of the real, MTU-limited TCP path. Linux handles
    # congestion control, ACKs, reordering and retransmission on both sides.
    ends = []
    rtts = []
    for i in range(6):
        with socket.create_server((f"127.0.0.{2*i+2}", 0)) as listener:
            left = socket.create_connection(
                listener.getsockname(), timeout=10, source_address=(f"127.0.0.{2*i+1}", 0)
            )
            right, _ = listener.accept()
            right.settimeout(10)
            ends.extend([left, right])
            start = time.monotonic_ns()
            left.sendall(b"x")
            right.sendall(right.recv(1))
            if left.recv(1) != b"x":
                raise RuntimeError("calibration failed")
            rtts.append((time.monotonic_ns() - start) / 1e6)
    print(outer.getsockname()[1], flush=True)
    channels = []
    for index in range(13):
        channel, _ = outer.accept()
        channel.settimeout(10)
        label = bytes([index])
        if channel.recv(1) != label:
            raise RuntimeError("unexpected relay channel")
        channel.sendall(label)
        channels.append(channel)
    control, *tunnels = channels
    control.settimeout(600)
    for tunnel, end in zip(tunnels, ends, strict=True):
        splice(tunnel, end)
    if control.recv(1) == b"!":
        print(round(statistics.median(rtts), 3), *link_stats(), flush=True)


def connect_bridge(port):
    """Wait for Lima to forward the private guest's loopback listener."""
    deadline = time.monotonic() + 20
    while True:
        try:
            return socket.create_connection((LOCAL, port), timeout=10)
        except ConnectionRefusedError:
            if time.monotonic() > deadline:
                raise
            time.sleep(0.05)


def route(dial, listener, left, right):
    """Route one peer connection through both ends of one Linux TCP link."""
    source, _ = dial.accept()
    target = socket.create_connection((LOCAL, listener), timeout=10)
    splice(source, left)
    splice(right, target)


def register(ctl, ends, stack, child):
    """Register every dial before timing. Preserve an early peer startup failure."""
    remaining = set(LINKS)
    while remaining:
        try:
            registration, _ = ctl.accept()
        except TimeoutError as exc:
            message = f"WAN registration timeout waiting for links {sorted(remaining)}"
            if child.poll() is not None:
                output, _ = child.communicate()
                message += f"\npeer process exited with {child.returncode}\n{output}"
            raise RuntimeError(message) from exc
        with registration, registration.makefile("rb") as stream:
            source, target, listener = map(int, stream.readline(64).split())
            remaining.remove((source, target))
            index = LINKS.index((source, target)) * 2
            dial = stack.enter_context(socket.create_server((LOCAL, 0)))
            dial.settimeout(30)
            threading.Thread(
                target=route, args=(dial, listener, *ends[index:index+2]), daemon=True
            ).start()
            registration.sendall(f"{dial.getsockname()[1]}\n".encode())


def workload_stats(output, workload, payload):
    """Validate the test's single per-message template summary, excluding the 8-byte tag."""
    pattern = (r"wan workload=(\w+) transactions=(\d+) transaction_bytes=(\d+) "
               r"workload_digest=([0-9a-f]{64})[ \t]*$")
    summary = re.search(pattern, output, re.MULTILINE)
    if output.count("wan workload=") != 1 or not summary or summary[1] != workload:
        raise ValueError("missing, duplicated or mismatched WAN workload")
    count, size = int(summary[2]), int(summary[3])
    # The fixture caps the batch at TRANSACTION_GOSSIP_MAX_SIZE. Small
    # payloads can fit the tag without room for a single complete transfer.
    if (count > 512 or not count <= size <= payload - 8 or bool(count) != bool(size)
            or (workload != "transactions" and count)
            or (workload == "transactions" and payload >= 4096 and not count)):
        raise ValueError("invalid WAN transaction count or byte size")
    return workload, count, size, summary[4]


def phase_messages(single_only):
    """Keep the expected delivery counts independent of what the child reports."""
    return {"single": PHASE_MESSAGES["single"]} if single_only else PHASE_MESSAGES


def batches(output, samples, payload, *, single_only=False):
    pattern = (r"wan phase=(\w+) batch=(\d+) messages=(\d+) bytes=(\d+) "
               r"elapsed_ns=(\d+)[ \t]*$")
    rows = re.findall(pattern, output, re.MULTILINE)
    phases = phase_messages(single_only)
    expected = [(phase, i) for phase in phases for i in range(samples)]
    if output.count("wan phase=") != len(rows) or [(r[0], int(r[1])) for r in rows] != expected:
        raise ValueError(f"missing or duplicated measurements\n{output}")
    for phase, batch, messages, size, elapsed in rows:
        count = phases[phase]
        if int(messages) != count or int(size) != payload * count or int(elapsed) <= 0:
            raise ValueError("wrong message or byte count")
        yield phase, int(batch), count, int(size), int(elapsed)


def checked_result(output, counters, args):
    """Check the actual configuration as well as the delivered bytes."""
    if (output.count("wan limits=") != 1
            or not re.search(rf"wan limits={args.limits}[ \t]*$", output, re.MULTILINE)):
        raise ValueError("missing, duplicated or mismatched WAN limits")
    summary = workload_stats(output, args.workload, args.payload)
    rows = batches(output, args.samples, args.payload, single_only=args.single_only)
    return list(rows), counters, summary


def relay_counters(line):
    """Require a positive probe RTT and traffic consistent with the relay's MTU."""
    fields = line.split()
    if (len(fields) != len(COUNTERS) or not re.fullmatch(r"[0-9]+(?:\.[0-9]+)?", fields[0])
            or float(fields[0]) <= 0 or not all(s.isdecimal() for s in fields[1:])):
        raise ValueError("invalid relay statistics")
    if not 12 * 1024 <= int(fields[1]) <= 1500 * int(fields[2]):
        raise ValueError("invalid relay traffic")
    # Snapshot IP counters after the queues. Final FIN/ACK packets may be
    # pending, but the queues cannot have seen more segments than IP sent.
    if int(fields[2]) + int(fields[3]) > int(fields[5]):
        raise ValueError("invalid relay packet accounting")
    return fields


def measure(binary, profile, seed, args):
    """Run one mesh. Unshaped loopback has no relay or link counters."""
    command = [str(binary.resolve()), "four_peer_tls_wan", "--ignored", "--nocapture"]
    env = dict(os.environ, IROHA_WAN_WORKLOAD=args.workload, IROHA_WAN_LIMITS=args.limits,
               IROHA_WAN_PAYLOAD_BYTES=str(args.payload), IROHA_WAN_SAMPLES=str(args.samples))
    if args.single_only:
        env["IROHA_WAN_SINGLE_ONLY"] = "1"
    else:
        env.pop("IROHA_WAN_SINGLE_ONLY", None)
    if profile == "loopback":
        env.pop("IROHA_WAN_CONTROL_PORT", None)
        output = subprocess.check_output(command, env=env, stderr=subprocess.STDOUT, text=True)
        return checked_result(output, [""] * len(COUNTERS), args)
    prefix = ["limactl", "shell", "--workdir", "/tmp", args.lima] if args.lima else []
    cmd = prefix + ["sudo", "-n", "python3", "-u", "-", "--bridge", profile, str(seed)]
    with ExitStack() as stack, Path(__file__).open("rb") as script:
        relay = stack.enter_context(subprocess.Popen(cmd, stdin=script, stdout=subprocess.PIPE))
        announced = relay.stdout.readline().strip()
        if not announced.isdigit() or not 1 <= int(announced) <= 65535:
            raise RuntimeError("WAN relay did not announce a valid port. Check the guest and netem setup.")
        port = int(announced)
        channels = []
        for index in range(13):
            channel = stack.enter_context(connect_bridge(port))
            label = bytes([index])
            channel.sendall(label)
            if channel.recv(1) != label:
                raise RuntimeError("incomplete WAN relay")
            channels.append(channel)
        control, *ends = channels
        ctl = stack.enter_context(socket.create_server((LOCAL, 0)))
        ctl.settimeout(30)
        env["IROHA_WAN_CONTROL_PORT"] = str(ctl.getsockname()[1])
        child = stack.enter_context(subprocess.Popen(
            command, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        ))
        register(ctl, ends, stack, child)
        output, _ = child.communicate()
        if child.returncode:
            raise RuntimeError(output)
        control.sendall(b"!")
        line = relay.stdout.readline().decode()
        if relay.wait():
            raise RuntimeError("relay statistics unavailable")
        return checked_result(output, relay_counters(line), args)


def paired_summary(timings, mib_per_mesh):
    """Compare equal byte counts. Resample matched meshes, never individual batches."""
    before, after = map(sum, zip(*timings))
    scale = mib_per_mesh * len(timings) * 1e9
    wins = sum(a > b for a, b in timings)
    result = (f"{scale / before:.3f} -> {scale / after:.3f} MiB/s "
              f"({before / after - 1:+.1%}), {wins}/{len(timings)} faster pairs")
    if len(timings) == 1:
        return result
    # Each draw includes all of a seed's batches from both fresh meshes.
    rng = random.Random(2103)
    ratios = []
    for _ in range(10_000):
        a, b = zip(*rng.choices(timings, k=len(timings)))
        ratios.append(sum(a) / sum(b))
    bounds = statistics.quantiles(ratios, n=40, method="inclusive")
    return (f"{result}, 95% paired bootstrap interval "
            f"[{bounds[0] - 1:+.1%}, {bounds[-1] - 1:+.1%}]")


def latency_summary(before, after):
    """Describe complete batches, with at least one observation in each reported tail."""
    count = len(before)
    fields = [("median", statistics.median(before), statistics.median(after))]
    if count >= 20:
        a, b = (statistics.quantiles(series, n=100, method="inclusive")
                for series in (before, after))
        fields.append(("p95", a[94], b[94]))
        if count >= 100:
            fields.append(("p99", a[98], b[98]))
    fields.append(("max", max(before), max(after)))
    return f"{count} batches per build, " + ", ".join(
        f"{name} {a / 1e6:.2f} -> {b / 1e6:.2f} ms" for name, a, b in fields
    )


def link_summary(before, after):
    """Each mesh has one snapshot covering both phases, warm-up and setup."""
    rtt = statistics.median(float(r[0]) for r in itertools.chain(before, after))
    (old_bytes, new_bytes), packets, drops, retries, timeouts, probes = (
        (sum(int(r[i]) for r in before), sum(int(r[i]) for r in after))
        for i in (1, 2, 3, 4, 6, 7)
    )
    loss = [d / (p + d) for p, d in zip(packets, drops, strict=True)]
    return (f"median probe RTT {rtt:.1f} ms, link traffic "
            f"{old_bytes / 2**20:.2f} -> {new_bytes / 2**20:.2f} MiB "
            f"({new_bytes / old_bytes - 1:+.1%}), drops {drops[0]} -> {drops[1]}, "
            f"observed loss {loss[0]:.3%} -> {loss[1]:.3%}, "
            f"TCP retransmissions {retries[0]} -> {retries[1]}, "
            f"timeouts {timeouts[0]} -> {timeouts[1]}, loss probes {probes[0]} -> {probes[1]}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", type=Path, nargs="+")
    parser.add_argument("--lima", help="running Linux Lima guest with loopback port forwarding")
    parser.add_argument("--profiles", choices=[*PROFILES, "loopback"], nargs="+",
                        default=list(PROFILES), help="shaped profiles or direct unshaped loopback")
    parser.add_argument("--pairs", type=int, default=1)
    parser.add_argument("--samples", type=int, default=3)
    parser.add_argument("--single-only", action="store_true",
                        help="retain both warm-ups and measure only single-message batches")
    parser.add_argument("--summary", action="store_true",
                        help="report paired throughput, uncertainty, batch latency and link counters on stderr")
    parser.add_argument("--seed", type=int, default=101)
    parser.add_argument("--payload", type=int, default=65536)
    parser.add_argument("--limits", choices=("tight", "core"), default="tight",
                        help="tight fixture or Core frame, queue and connection limits")
    parser.add_argument("--workload", choices=("transactions", "opaque", "pattern"),
                        default="transactions", help="payload contents (default: transactions)")
    args = parser.parse_args()
    if not (1 <= len(args.binaries) <= 2 and args.pairs > 0 and args.samples > 0
            and 8 <= args.payload <= 262144 and 0 < args.seed < 2**28 - args.pairs):
        parser.error("use one or two binaries, positive pairs, samples and seed, 8–262144 bytes")
    if len({binary.name for binary in args.binaries}) != len(args.binaries):
        parser.error("binary filenames must be distinct because they label the CSV rows")
    if len(set(args.profiles)) != len(args.profiles):
        parser.error("profiles must be distinct within a run")
    if args.summary and len(args.binaries) != 2:
        parser.error("--summary requires two binaries in baseline, candidate order")
    writer = csv.writer(sys.stdout)
    writer.writerow(["binary", "profile", "seed", "payload", "limits", "phase", "batch", "messages",
                     "bytes", "elapsed_ns", *COUNTERS, "workload", "transactions", "transaction_bytes",
                     "workload_digest"])
    expected = None
    phases = phase_messages(args.single_only)
    timings = {(profile, phase): [] for profile in args.profiles for phase in phases}
    latency = {(profile, phase, b): [] for profile, phase in timings for b in args.binaries}
    snapshots = {(profile, b): [] for profile in args.profiles for b in args.binaries}
    for i in range(args.pairs):
        for profile in args.profiles:
            pair = []
            totals = {}
            for binary in args.binaries[::1 if i % 2 == 0 else -1]:
                seed = args.seed + i
                rows, counters, summary = measure(binary, profile, seed, args)
                if expected is None:
                    expected = summary
                elif summary != expected:
                    parser.error(f"mismatched workload template for {binary.name} on {profile} "
                                 f"seed {seed}: expected {expected}, got {summary}")
                if args.summary:
                    totals[binary] = {phase: 0 for phase in phases}
                    snapshots[profile, binary].append(counters)
                for row in rows:
                    pair.append([binary.name, profile, seed, args.payload, args.limits,
                                 *row, *counters, *summary])
                    if args.summary:
                        phase, _, _, _, elapsed = row
                        totals[binary][phase] += elapsed
                        latency[profile, phase, binary].append(elapsed)
            if args.summary:
                for phase in phases:
                    timings[profile, phase].append(tuple(totals[b][phase] for b in args.binaries))
            writer.writerows(pair)
            sys.stdout.flush()
    if args.summary:
        print(f"{args.binaries[0].name} -> {args.binaries[1].name}", file=sys.stderr)
        for profile in args.profiles:
            if profile != "loopback":
                print(profile, link_summary(*(snapshots[profile, b] for b in args.binaries)),
                      file=sys.stderr)
            for phase, count in phases.items():
                mib = args.payload * args.samples * count / 2**20
                print(profile, phase, paired_summary(timings[profile, phase], mib), file=sys.stderr)
                print(profile, phase, latency_summary(*(latency[profile, phase, b] for b in args.binaries)),
                      file=sys.stderr)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--bridge"]:
        bridge(sys.argv[2], int(sys.argv[3]))
    else:
        main()
