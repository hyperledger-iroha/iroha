"""Start four disposable loopback iroha3d validators and admit a nonvoting P2P identity."""

import argparse
import beacon_bootstrap
import binascii
from contextlib import ExitStack
import json
from pathlib import Path
import re
import secrets
import socket
import subprocess
import sys
import tempfile
import time
import tomllib
from urllib.error import HTTPError
from urllib.request import urlopen


def free_base(requested=None):
    """Find a contiguous range for four Torii and five P2P listeners."""
    if requested is not None and not 1024 <= requested <= 65526:
        raise ValueError("base port must leave room for ten unprivileged loopback ports")
    attempts = 100 if requested is None else 1
    for _ in range(attempts):
        base = 20000 + secrets.randbelow(25000) if requested is None else requested
        try:
            with ExitStack() as stack:
                for port in range(base, base + 10):
                    sock = stack.enter_context(socket.socket())
                    sock.bind(("127.0.0.1", port))
            return base
        except OSError:
            continue
    raise RuntimeError("no contiguous loopback ports available")


def address(port):
    text = f"addr:127.0.0.1:{port}"
    crc = binascii.crc_hqx(text.encode("ascii"), 0xffff)
    return f"{text}#{crc:04X}"


def select_wire_transaction_cap(manifest, frame_bytes):
    """Keep the signed block cap and select a transaction cap within its packing reserve."""
    parameters = [tx["parameters"] for tx in manifest["transactions"] if tx.get("parameters")]
    if len(parameters) != 1:
        raise ValueError("expected one complete Kagami genesis parameter set")
    policy = parameters[0]
    proposal_cap = policy["sumeragi"]["max_block_bytes"]
    if not 512 <= frame_bytes <= proposal_cap - 65_536:
        raise ValueError("transaction exceeds the signed global block packing budget")
    transaction = policy["transaction"]
    for key in ("max_tx_bytes", "max_decompressed_bytes"):
        transaction[key] = max(transaction[key], frame_bytes)


def full_block_policy_catalog(source):
    """Configure normal public lanes whose signed DA policies use the block's reserved space."""
    nexus = tomllib.loads(source).get("nexus", {})
    if "lane_catalog" in nexus or "lane_count" in nexus:
        raise ValueError("disposable genesis already specifies a lane catalog")
    lanes = []
    for index in range(513):
        alias = "default" if index == 0 else f"observer-data-availability-{index:04d}-".ljust(128, "x")
        lanes.append(f'[[nexus.lane_catalog]]\nindex = {index}\nalias = "{alias}"\nmetadata = {{}}\n')
    section = r"(?m)^\[nexus\][ \t]*$"
    if re.search(section, source):
        source = re.sub(section, "[nexus]\nlane_count = 513", source, count=1)
    else:
        source += "\n[nexus]\nlane_count = 513\n"
    return source + "\n" + "\n".join(lanes)


def sign_genesis(args, net, manifest):
    """Sign a modified disposable manifest with the original local operator identity."""
    staged = net / "fixture-genesis.json"
    staged.write_text(json.dumps(manifest, ensure_ascii=False))
    bundle = {"--out-file": "genesis.signed.nrt", "--bound-manifest-out": "genesis.json",
              "--expected-hash-out": "genesis.expected_hash", "--nexus-context-output": "nexus-amx-context.v1.bin"}
    with tempfile.TemporaryDirectory(dir=net, prefix="fixture-genesis-") as temporary:
        output = Path(temporary)
        command = [args.kagami, "genesis", "sign", staged, "--private-key-file", net / "genesis.private_key",
                   "--config", net / "peer0.toml"]
        for flag, name in bundle.items():
            command.extend([flag, output / name])
        subprocess.run(command, check=True, cwd=net, stdout=subprocess.DEVNULL, timeout=args.timeout)
        for name in bundle.values():
            (output / name).replace(net / name)
    staged.unlink()


def append_genesis_instruction(args, net, generator):
    """Append a fixture instruction to the signed disposable genesis."""
    instruction = subprocess.check_output(generator, text=True, timeout=args.timeout)
    manifest = json.loads((net / "genesis.json").read_text())
    manifest["transactions"][-1]["instructions"].append(json.loads(instruction))
    sign_genesis(args, net, manifest)


def prepare(args, work, base):
    """Generate fresh identities and add the observer to the transport allowlist."""
    net = work / "network"
    # No seed or preexisting output. Each call creates independent disposable keys.
    consensus = (["--consensus-mode", "npos", "--npos-epoch-blocks", str(args.npos_epoch_blocks)]
                 if args.npos_epoch_blocks is not None else [])
    subprocess.run([args.kagami, "localnet", "generate", *consensus,
                    *(["--sample-asset"] if args.sample_asset else []), "--peers", "4",
                    "--bind-host", "127.0.0.1", "--public-host", "127.0.0.1",
                    "--base-api-port", str(base), "--base-p2p-port", str(base + 5),
                    "--chain-id", "makoto-local-observer", "--out-dir", net],
                   check=True, stdout=subprocess.DEVNULL, cwd=work)
    if getattr(args, "full_block_policy_catalog", False):
        for index in range(4):
            config = net / f"peer{index}.toml"
            config.write_text(full_block_policy_catalog(config.read_text()))
    if getattr(args, "wire_transaction_cap", None) is not None:
        manifest = json.loads((net / "genesis.json").read_text())
        select_wire_transaction_cap(manifest, args.wire_transaction_cap)
        sign_genesis(args, net, manifest)
    if args.fee_issuer_tool:
        append_genesis_instruction(args, net, [args.fee_issuer_tool, "fee-issuer-instruction", net / "client.toml",
                                               net / "genesis.public_key", net / "genesis.signed.nrt"])
    if getattr(args, "role_manager_tool", None):
        append_genesis_instruction(args, net, [args.role_manager_tool, "role-manager-instruction", net / "client.toml"])
    observer = net / "nodes/observer"
    node = subprocess.run([args.kagami, "node", "init", "--dir", observer,
                           "--public-address", f"127.0.0.1:{base + 9}",
                           "--api-address", f"127.0.0.1:{base + 4}"],
                          capture_output=True, check=True, text=True, cwd=work)
    fields = dict(line.split(": ", 1) for line in node.stdout.splitlines() if ": " in line)
    key, possession = fields["public_key"], fields["pop_hex"]
    template = (net / "peer0.toml").read_text()
    model = tomllib.loads(template)
    if key in {entry["public_key"] for entry in model["trusted_peers_pop"]}:
        raise ValueError("observer key collides with a validator")
    for index in range(4):
        path = net / f"peer{index}.toml"
        text = path.read_text()
        doc = tomllib.loads(text)
        for section in ("network", "torii"):
            if not doc[section]["address"].startswith("addr:127.0.0.1:"):
                raise ValueError("expected generated loopback listener")
        peers = [*doc["trusted_peers"], f"{key}@{address(base + 9)}"]
        text, count = re.subn(r"^trusted_peers = .+$", "trusted_peers = " + json.dumps(peers),
                              text, flags=re.MULTILINE)
        if count != 1:
            raise ValueError("unexpected generated trusted peers syntax")
        path.write_text(text + "\n[[trusted_peers_pop]]\npublic_key = " + json.dumps(key)
                        + "\npop_hex = " + json.dumps(possession) + "\n")
    text = re.sub(r"^public_key = .+$", "public_key = " + json.dumps(key), template,
                  count=1, flags=re.MULTILINE)
    text = text.replace(json.dumps(model["data_dir"]), json.dumps(str(observer)))
    text = text.replace('role = "validator"', 'role = "observer"')
    for current, target in [(base + 5, base + 9), (base, base + 4)]:
        text = text.replace("address = " + json.dumps(address(current)),
                            "address = " + json.dumps(address(target)))
    parsed = tomllib.loads(text)
    if (parsed["sumeragi"]["role"] != "observer" or parsed["public_key"] != key
            or Path(parsed["data_dir"]).resolve() != observer
            or parsed["network"]["address"] != address(base + 9)):
        raise ValueError("unexpected generated observer configuration")
    (net / "observer.toml").write_text(text)
    return net, model["public_key"]


def wait_height(peers, base, target, timeout):
    """Require every daemon to report the target committed height."""
    deadline = time.monotonic() + timeout
    delay = 0.25
    while time.monotonic() < deadline:
        for index, peer in enumerate(peers):
            if peer.poll() is not None:
                raise RuntimeError(f"validator {index} exited with {peer.returncode}")
        try:
            for index in range(4):
                with urlopen(f"http://127.0.0.1:{base + index}/status", timeout=2) as reply:
                    data = json.load(reply)
                if data["blocks"] < target or data["peers"] < 3:
                    break
            else:
                return
        except HTTPError as error:
            if error.code in (429, 503):
                delay = min(5, delay * 2)
        except OSError:
            pass
        time.sleep(min(delay, max(0, deadline - time.monotonic())))
    raise TimeoutError(f"validators failed to reach height {target}")


def close_peers(peers):
    """Shut down only children launched in this run."""
    for peer in peers:
        if peer.poll() is None:
            peer.terminate()
    for peer in peers:
        peer.wait()


def large_transaction(args, net, size):
    """Submit a ping carrying large signed metadata without placing the payload in argv."""
    if not 1 <= size <= 16 * 1024 * 1024:
        raise ValueError("large transaction size is outside the payload bound")
    cli = [args.iroha, "-c", net / "client.toml"]
    instruction = subprocess.check_output(
        [*cli, "--emit-instructions", "tx", "ping", "--msg", "Makoto large block"], cwd=net)
    with tempfile.NamedTemporaryFile(dir=net, mode="w", suffix=".json") as metadata:
        json.dump({"observer_test": "m" * size}, metadata)
        metadata.flush()
        subprocess.run([*cli, "--metadata", metadata.name, "--fee-payer", "authority",
                        "tx", "stdin"], input=instruction, cwd=net, check=True,
                       stdout=subprocess.DEVNULL, timeout=args.timeout)


def wire_ttl_config(source, timeout, *, validator=False):
    """Keep both ends of the generated wire workload valid during its commit wait."""
    section, field = ("queue", "transaction_time_to_live_ms") if validator else ("transaction", "time_to_live_ms")
    model = tomllib.loads(source)
    ttl = model[section][field]
    wanted = min(86_400_000, max(ttl, timeout * 1000))
    if wanted == ttl:
        return source
    # Change only the generated transaction field and verify the complete TOML
    # before using the temporary client in the same directory as its inputs.
    result, count = re.subn(rf"(?m)^{field} = \d+$", f"{field} = {wanted}", source)
    model[section][field] = wanted
    if count != 1 or tomllib.loads(result) != model:
        raise ValueError(f"unexpected Kagami {section}.{field} field")
    return result


def full_block_producer_config(source):
    """Give stock debug validators time to prepare the 513-lane policy bundle under host load."""
    model = tomllib.loads(source)
    timings = {"build_timeout_ms": 45_000, "view_timeout_base_ms": 60_000, "view_timeout_max_ms": 120_000}
    if timings.keys() & model["sumeragi"].keys():
        raise ValueError("fixture already selects local block preparation timeouts")
    additions = "\n".join(f"{key} = {value}" for key, value in timings.items())
    edited, count = re.subn(r"(?m)^\[sumeragi\][ \t]*$", "[sumeragi]\n" + additions, source)
    model["sumeragi"].update(timings)
    if count != 1 or tomllib.loads(edited) != model:
        raise ValueError("unexpected generated local consensus configuration")
    return edited


def run(args, work):
    base = free_base(args.base_port)
    net, remote = prepare(args, work, base)
    if args.load_driver is not None:
        for index in range(4):
            config = net / f"peer{index}.toml"
            source = wire_ttl_config(config.read_text(), args.timeout, validator=True)
            if args.full_block_policy_catalog:
                source = full_block_producer_config(source)
            config.write_text(source)
    with ExitStack() as stack:
        peers = []
        stack.callback(close_peers, peers)
        def start(fresh):
            for i in range(4):
                log = stack.enter_context((work / f"validator-{i}.log").open("ab"))
                command = [args.irohad, "--config", net / f"peer{i}.toml"]
                if args.full_block_policy_catalog:
                    command.append("--sora")
                if fresh:
                    command.append("--sumeragi-assert-fresh-key")
                peers.append(subprocess.Popen(command, cwd=net, stdout=log, stderr=subprocess.STDOUT))
        start(True)
        height = 1
        wait_height(peers, base, height, args.timeout)
        if args.npos_epoch_blocks is not None:
            beacon_bootstrap.install(net, args.beacon_seat_daemon, args.beacon_bootstrap)
            height = 5
            wait_height(peers, base, height, args.timeout)
            close_peers(peers)
            peers.clear()
            start(False)
            wait_height(peers, base, height, args.timeout)
        store = net / "nodes/peer0/state/kura/blocks/canonical"
        print(f"network {net}\nvalidator_store {store}\nremote {remote}\nheight {height}\nready", flush=True)
        for line in sys.stdin:
            cmd = line.strip()
            if cmd == "stop":
                break
            if (cmd == "advance" or cmd.startswith("large ")) and args.iroha is None:
                raise ValueError("advance and large require --iroha")
            if cmd.startswith("large "):
                try:
                    large_transaction(args, net, int(cmd.split()[1]))
                except subprocess.CalledProcessError as error:
                    print(f"refused {error.returncode}", flush=True)
                    continue
            elif cmd.startswith("wire "):
                if args.load_driver is None:
                    raise ValueError("wire workload requires --load-driver")
                _, total, count = cmd.split()
                with tempfile.NamedTemporaryFile(dir=net, mode="w", suffix=".toml") as client:
                    client.write(wire_ttl_config((net / "client.toml").read_text(), args.timeout))
                    client.flush()
                    subprocess.run([args.load_driver, "submit", client.name, str(int(total)),
                                    str(int(count))], check=True, timeout=args.timeout, cwd=net,
                                   stdout=subprocess.DEVNULL)
            elif cmd == "advance":
                subprocess.run([args.iroha, "-c", net / "client.toml", "--fee-payer", "authority",
                            "tx", "ping", "--msg", f"Makoto observer height {height + 1}", "--no-wait"],
                           stdout=subprocess.DEVNULL, cwd=net, check=True, timeout=args.timeout)
            else:
                raise ValueError("expected advance, large BYTES, wire TOTAL COUNT or stop")
            height += 1
            wait_height(peers, base, height, args.timeout)
            print(f"committed {height}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iroha", type=lambda p: Path(p).resolve(strict=True),
                        help="client executable for advance and large workloads")
    for name in ("kagami", "irohad"):
        parser.add_argument("--" + name, required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--role-manager-tool", type=Path, help="Rust helper granting role management to the disposable sample issuer")
    parser.add_argument("--fee-issuer-tool", type=Path, help="Rust test helper producing the genesis fee-definition ownership transfer")
    parser.add_argument("--sample-asset", action="store_true",
                        help="seed an independent global asset for transfer State comparisons")
    parser.add_argument("--npos-epoch-blocks", type=int,
                        help="sign an NPoS genesis with this epoch length (minimum 7 for the ceremony)")
    parser.add_argument("--beacon-bootstrap", type=Path,
                        help="native taira_beacon_bootstrap conductor for the NPoS genesis ceremony")
    parser.add_argument("--beacon-seat-daemon", type=Path,
                        help="iroha3d_taira executable that serves the native per-seat ceremony")
    parser.add_argument("--wire-transaction-cap", type=int,
                        help="sign a disposable genesis allowing one workload transaction of this framed size")
    parser.add_argument("--full-block-policy-catalog", action="store_true",
                        help="sign a 513-lane public DA policy catalog for the exact proposal limit workload")
    parser.add_argument("--load-driver", type=lambda p: Path(p).resolve(strict=True),
                        help="Rust signed batch generator for near-limit workload tests")
    parser.add_argument("--base-port", type=int,
                        help="first Torii port, with P2P ports beginning five ports later")
    parser.add_argument("--work-dir", type=Path,
                        help="create a private directory for this disposable network and its validator logs")
    parser.add_argument("--timeout", type=int, default=240)
    args = parser.parse_args()
    if args.full_block_policy_catalog and (args.npos_epoch_blocks is None or args.wire_transaction_cap is None):
        parser.error("the signed full-block catalog requires NPoS and a single-transaction cap")
    if args.npos_epoch_blocks is not None:
        if args.npos_epoch_blocks < 7 or args.beacon_bootstrap is None:
            parser.error("NPoS needs --beacon-bootstrap and at least seven epoch blocks for H5 installation and its pulse")
        args.beacon_bootstrap = args.beacon_bootstrap.resolve(strict=True)
        seat_daemon = args.beacon_seat_daemon or args.irohad.with_name("iroha3d_taira")
        args.beacon_seat_daemon = seat_daemon.resolve(strict=True)
    if args.work_dir is not None:
        args.work_dir.mkdir(mode=0o700)
        run(args, args.work_dir.resolve())
        return
    with tempfile.TemporaryDirectory(prefix="makoto-p2p-validators-") as temp:
        run(args, Path(temp).resolve())


if __name__ == "__main__":
    main()
