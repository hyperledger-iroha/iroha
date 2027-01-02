#!/usr/bin/env python3
"""Rehearse a Taira cutover on four disposable loopback validators of this machine.

    python3 scripts/taira_local_rehearsal.py update --former-bin DIR --candidate-bin DIR --run DIR
    python3 scripts/taira_local_rehearsal.py pre-cutover --candidate-bin DIR --stores DIR --run DIR
    python3 scripts/taira_local_rehearsal.py replacement --former-bin DIR --candidate-bin DIR --run DIR

A binary directory holds `iroha3d_taira`, `iroha` and `kagami` of one release. The run directory
must not exist. The update candidate must support `--check-config --check-safety-record`.
The directory receives `evidence.json`, the logs and, with `--keep`, the generated networks.

The script builds nothing, uses no service manager and names no host other than 127.0.0.1. It
generates every key itself and signals only its own unreaped children. One network path serves
the whole run, because a generated configuration holds absolute paths. Therefore two copies of
one store can never run at the same time.

It does not replace the run on the real host: systemd, AppArmor, Inrou guests, beacon custody,
the edge and the native dispatcher are not exercised here. Its one-time keys (XMSS) are short-lived,
so it says nothing about the hours that a real founding takes for them.
"""
from __future__ import annotations

import argparse
import contextlib
from decimal import Decimal
import hashlib
import json
import os
from pathlib import Path
import random
import re
import resource
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
import tomllib
import traceback
import urllib.parse
import urllib.request

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
from sccp_reference.keccak import keccak256  # noqa: E402
import taira_deploy_genesis as founding  # noqa: E402

PEERS = range(4)
PROGRAMS = ("iroha3d_taira", "iroha", "kagami")
SIGNER_FD = 198  # Fixed by crates/irohad/src/taira_runtime_signer.rs.
SIGNER_BYTES = 71
CITIZENS = Path("runtime/taira-parliament-citizens")
EVM_CONTRACT = "contracts/evm/sccp/SccpTairaXor.sol:SccpTairaXor"
EVM_DEPLOYER = bytes.fromhex("4e59b44847b379578588920ca78fbf26c0b4956c")
ETHEREUM_TAG = 0x41
ETHEREUM_ROUTE, FOUNDED_ROUTE = "taira_eth_xor", "taira_ton_testnet_kusd"
WAIT = {"generate": 600, "start": 300, "probe": 600, "transaction": 240, "stop": 90, "settle": 60}
MARKS = ("*.contradicted", "*.violation")
MISBEHAVIOUR = "evidence of misbehaviour"  # Logged by crates/iroha_core/src/sumeragi/node.rs.
OLD_GENESIS = "cannot read signed genesis"  # Raised by crates/irohad/src/replay_check.rs.
XMSS_DEPTH = 16  # One-time keys for 32,768 blocks. The founding itself has no option for this.
GENERATE = ("import sys; from pathlib import Path; sys.path.insert(0, sys.argv[1]); "
            f"import json, taira_deploy_genesis as g; g.XMSS_DEPTH = {XMSS_DEPTH}; a = sys.argv[2:]; "
            "g.RACE_STEPS = json.loads(a[5]); g.CLOCK_KEY = a[6]; "
            "print(g._generate(Path(a[0]), Path(a[1]), int(a[2]), int(a[3]), a[4]))")


class Refusal(Exception):
    """A requirement of the rehearsal does not hold."""


def require(condition, reason):
    if not condition:
        raise Refusal(reason)


# Pure decisions ---------------------------------------------------------------------------------

def start_decision(state: Path, records: Path, installation: Path) -> list[str]:
    """Consume the one-shot first-boot token exactly as the generated launcher does."""
    token = state / "sumeragi-first-boot"
    history = os.path.lexists(records) or os.path.lexists(installation)
    if os.path.lexists(token):
        info = token.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_size == 0, f"{token} is not an empty token")
        require(not history, f"{token} exists beside signing history")
        token.unlink()
        return ["--sumeragi-assert-fresh-key"]
    require(history, f"{state} has neither signing history nor a first-boot token")
    return []


def manifest(root: Path) -> dict:
    """Bind every name, type, permission and byte below `root`."""
    rows = {}
    for path in sorted(root.rglob("*")):
        info = path.lstat()
        name, mode = path.relative_to(root).as_posix(), stat.S_IMODE(info.st_mode)
        if stat.S_ISREG(info.st_mode):
            with path.open("rb") as source:
                rows[name] = [mode, info.st_size, hashlib.file_digest(source, "sha256").hexdigest()]
        elif stat.S_ISDIR(info.st_mode):
            rows[name] = [mode]
        elif stat.S_ISLNK(info.st_mode):
            rows[name] = ["link", os.readlink(path)]
        elif not stat.S_ISSOCK(info.st_mode):
            raise Refusal(f"unexpected file type at {path}")
    return rows


def manifest_digest(rows: dict) -> str:
    return hashlib.sha256(json.dumps(rows, sort_keys=True).encode()).hexdigest()


def changes(before: dict, after: dict) -> list[str]:
    return sorted(k for k in before.keys() | after.keys() if before.get(k) != after.get(k))


def hash_journal(path: Path) -> list[str]:
    raw = path.read_bytes()
    require(raw and len(raw) % 32 == 0, f"{path} is not a journal of 32-byte block hashes")
    return [raw[i:i + 32].hex() for i in range(0, len(raw), 32)]


def agreed_history(journals: list[list[str]]) -> list[str]:
    """Return the longest journal after checking that every other one is its prefix."""
    longest = max(journals, key=len)
    for journal in journals:
        require(longest[:len(journal)] == journal, "validators hold different blocks at one height")
    return longest


def check_replay(replay: dict, tip: int):
    """Require every block of the stopped store to reproduce its certified result."""
    require(replay.get("outcome") == "matched" and replay.get("tip_height") == tip
            and replay.get("replayed_to") == tip and replay.get("divergence") is None
            and replay.get("missing_height") is None, "the replay did not match through the tip")


def early_replay_start(replay: dict, tip: int, stderr: bytes) -> dict:
    """Sumeragi §16.6 requires signed-genesis replay without certified complete State."""
    check_replay(replay, tip)
    start = replay["start"]
    if start["source"] == "snapshot":
        require(0 < start["height"] < tip, "the earlier image did not exercise suffix replay")
    else:
        reason = (b"check-replay: no usable snapshot (A snapshot without certified complete-State authority "
                  b"requires original signed-genesis and certified-history execution); replaying from signed genesis")
        require(start == {"source": "genesis", "height": 0} and reason in stderr.splitlines(),
                "the earlier snapshot was skipped without the native complete-State refusal")
    return start


def check_probes(config: dict, replay: dict, safety: dict, tip: int) -> dict:
    """Accept one validator only on the three candidate reports the qualification demands."""
    require(config.get("status") == "ready", "the configuration check has no signed genesis")
    check_replay(replay, tip)
    height, records = safety.get("root_height"), safety.get("records")
    require(type(height) is int and height > 0 and type(records) is int and records > 0,
            "the global safety record is not readable")
    return {"network_id": config["node_identity"]["network_id"], "tip_height": tip,
            "replay_start": replay.get("start"), "root_height": height, "records": records}


def refused_history(exit_code: int, stdout: bytes, stderr: bytes) -> dict:
    """Accept only a refusal that comes from decoding the old genesis block.

    The replay decodes block 1 before it compares the network identity. A refusal for any other
    reason, such as another network or a lane layout, would show nothing about the old format.
    """
    typed = None
    with contextlib.suppress(ValueError):
        typed = json.loads(stdout)
    require(exit_code != 0, "the candidate accepted a store from before the cutover")
    require(OLD_GENESIS.encode() in stderr, "the candidate refused the store for another reason")
    # The updater reaches its typed decision (status 42) only through a report on stdout.
    return {"exit": exit_code, "typed_report": isinstance(typed, dict),
            "reason": stderr[stderr.index(OLD_GENESIS.encode()):][:400].decode(errors="replace")}


def word(value) -> bytes:
    """Read 32 or 20 bytes from either JSON form of the CLI."""
    raw = bytes(value) if isinstance(value, list) else bytes.fromhex(value.removeprefix("0x"))
    require(len(raw) in (20, 32), "expected an identity word")
    return raw


def like(raw: bytes, sample):
    """Render bytes in the JSON form that the CLI used for `sample`."""
    if isinstance(sample, list):
        return list(raw)
    return ("0x" if sample.startswith("0x") else "") + raw.hex()


def constructor(network_id: bytes, instance: bytes, tag: int, revision: int, cap: int, pin: dict) -> bytes:
    """The nine ABI words of `ConstructorArgsV1` (specs/sccp.md §5.2.1)."""
    numbers = lambda *values: [value.to_bytes(32, "big") for value in values]
    return b"".join([network_id, instance, *numbers(tag, revision, cap, pin["generation"]),
                     word(pin["committee_root"]), *numbers(pin["start_height"], pin["until_ms"])])


def evm_address(arguments: bytes) -> bytes:
    """Address that Core recomputes for the locked creation code, the fixed proxy and zero salt."""
    lock = json.loads((SCRIPTS / "contract_tooling/artifact-lock.json").read_bytes())
    code = lock["targets"]["evm"]["contracts"][EVM_CONTRACT]["creation_bytecode_hex"]
    init = keccak256(bytes.fromhex(code.removeprefix("0x")), arguments)
    return keccak256(b"\xff", EVM_DEPLOYER, bytes(32), init)[12:]


def registration(capabilities: dict, network, cap: int) -> dict:
    """Build a revision 1 registration for this network. No contract is deployed anywhere.

    Taira checks the address and the committee pin. It cannot check `runtime_code_hash`,
    which reviewers compare with the real deployment, so the rehearsal uses a marker.
    """
    current = capabilities["current_generation"]
    require(current is not None, "the network has no SCCP committee generation")
    sample = current["committee_root"]
    pin = {"generation": current["generation"], "committee_root": sample,
           "start_height": current["start_height"], "until_ms": current["deadline_ms"]}
    arguments = constructor(word(capabilities["network_id"]), word(capabilities["consensus_instance"]),
                            ETHEREUM_TAG, 1, cap, pin)
    return {"action": "register_route", "payload": {
        "network": network, "revision": 1, "max_wrapped_supply": str(cap), "initial_committee": pin,
        "deployment": {"family": "evm", "deployment": {
            "address": like(evm_address(arguments), sample),
            "runtime_code_hash": like(hashlib.sha256(b"rehearsal, no contract").digest(), sample)}}}}


def activation_of(route: dict, revision: int = 1) -> str | None:
    record = route["revisions"].get(str(revision))
    if record is None:
        return None
    value = record["activation"]
    return value["activation"] if isinstance(value, dict) else value


def operator_client(template: str, public_key: str, private_key_file: Path) -> str:
    """Rebind a generated citizen client to the operator without touching its other settings."""
    for key, value in (("public_key", public_key), ("private_key_file", str(private_key_file))):
        template, count = re.subn(rf"(?m)^{key}\s*=.*$", lambda _: f"{key} = {json.dumps(value)}", template)
        require(count == 1, f"the client configuration does not hold one {key}")
    return template


# Evidence ---------------------------------------------------------------------------------------

class Evidence:
    """Rewrite one JSON file after every step, so an interrupted run keeps what it showed."""

    def __init__(self, run: Path, case: str):
        self.path = run / "evidence.json"
        self.data = {"schema": "iroha.taira.local-rehearsal.v1", "case": case, "accepted": False,
                     "started": time.strftime("%FT%TZ", time.gmtime()), "steps": [], "open": []}
        self.write()

    def write(self):
        temporary = self.path.with_suffix(".tmp")
        temporary.write_text(json.dumps(self.data, indent=2, sort_keys=True) + "\n")
        temporary.replace(self.path)

    @contextlib.contextmanager
    def step(self, name: str):
        row = {"step": name, "passed": False}
        self.data["steps"].append(row)
        print(f"{name} ...", flush=True)
        began = time.monotonic()
        try:
            yield row
            row["passed"] = True
        except BaseException as error:
            row["failure"] = f"{type(error).__name__}: {error}"
            raise
        finally:
            row["seconds"] = round(time.monotonic() - began, 1)
            self.write()
            print(f"{name}: {'passed' if row['passed'] else row.get('failure')}", flush=True)

    def leave_open(self, text: str):
        self.data["open"].append(text)
        self.write()


# Processes --------------------------------------------------------------------------------------

class Bounds:
    """Every wait ends at its own limit or at the end of the run, whichever is first."""

    def __init__(self, minutes: float, patience: float):
        self.end, self.patience = time.monotonic() + minutes * 60, patience

    def seconds(self, kind: str) -> float:
        left = self.end - time.monotonic()
        require(left > 0, "the run exceeded --max-minutes")
        return min(WAIT[kind] * self.patience, left)

    def until(self, kind: str, what: str, check, interval=0.5):
        limit = time.monotonic() + self.seconds(kind)
        while True:
            value = check()
            if value:
                return value
            require(time.monotonic() < limit, f"timeout while waiting for {what}")
            time.sleep(interval)


def environment(run: Path, **extra) -> dict:
    """No inherited credentials or daemon overrides, and no way out through a proxy."""
    closed = "http://127.0.0.1:9"
    return {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": str(run / "home"), "TMPDIR": str(run / "tmp"),
            "LC_ALL": "C", "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1",
            **{key: closed for key in ("http_proxy", "https_proxy", "all_proxy",
                                       "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY")}, **extra}


def listening(port: int) -> bool:
    with socket.socket() as probe:
        probe.settimeout(1)
        return probe.connect_ex(("127.0.0.1", port)) == 0


def free_ports() -> tuple[int, int]:
    """Pick four API and four P2P ports that nothing on this machine uses now."""
    for _ in range(200):
        base = random.randrange(40000, 48000, 10)
        ports = [*range(base, base + 8)]
        try:
            for port in ports:
                with socket.socket() as held:
                    held.bind(("127.0.0.1", port))
        except OSError:
            continue
        return base, base + 4
    raise Refusal("no free loopback ports")


def clone(source: Path, target: Path):
    """Copy without sharing an inode. APFS clones cost no space until a file changes."""
    require(not os.path.lexists(target), f"{target} exists")
    if sys.platform == "darwin":
        subprocess.run(["/bin/cp", "-cRp", source, target], check=True, stdin=subprocess.DEVNULL)
    else:
        shutil.copytree(source, target, symlinks=True)


class Release:
    """Private copies of one release's programs, so a rebuild cannot change a running case."""

    def __init__(self, name: str, source: Path, run: Path, scripts: Path):
        self.name, self.scripts, self.bin = name, scripts, run / "bin" / name
        self.bin.mkdir(parents=True)
        self.facts = {}
        for program in PROGRAMS:
            original = (source / program).resolve(strict=True)
            clone(original, self.bin / program)
            (self.bin / program).chmod(0o755)
            with original.open("rb") as stream:
                self.facts[program] = hashlib.file_digest(stream, "sha256").hexdigest()


class Network:
    """The one live network path of a run: `<run>/found/network`."""

    def __init__(self, run: Path, bounds: Bounds):
        self.run, self.bounds = run, bounds
        self.founding = run / "found"
        self.root = self.founding / "network"
        self.children: dict[int, subprocess.Popen] = {}
        self.others: list[subprocess.Popen] = []
        self.phase, self.api = "", 0

    # Generation and copies

    def operator_key(self, release: Release) -> str:
        """Make the throwaway key of the SCCP operator. No founding starts without its public half."""
        return self.key(release, "operator")

    def clock_key(self, release: Release) -> str:
        """The same for the account that sends the supports for the race steps. Every network of a run has the same."""
        made = self.run / "clock/public.key"
        return made.read_text().strip() if made.exists() else self.key(release, "clock")

    def key(self, release: Release, name: str) -> str:
        key = self.run / name
        subprocess.run([release.bin / "kagami", "keys", "--algorithm", "ed25519", "--out-dir", key], check=True,
                       env=environment(self.run), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, timeout=60)
        public = (key / "public.key").read_text().strip()
        require(re.fullmatch("ed0120[0-9A-F]{64}", public), f"unexpected form of the key for {name}")
        return public

    def race_evidence(self) -> list:
        """Make a file for each race step that stands for its evidence, in the form of `RACE_STEPS`."""
        folder, table = self.run / "race-evidence", []
        folder.mkdir(exist_ok=True)
        for step, height, _ in founding.RACE_STEPS:
            content = f"Local rehearsal of the race step {step}. This proves nothing.\n".encode()
            (folder / step).write_bytes(content)
            table.append((step, height, (str(folder / step), hashlib.sha256(content).hexdigest())))
        return table

    def generate(self, release: Release, operator: str) -> str:
        self.founding.mkdir(mode=0o700)
        self.api, p2p = free_ports()
        # The host's own genesis sequence, in a child so that two releases' modules never mix.
        command = [sys.executable, "-I", "-c", GENERATE, release.scripts, self.founding, release.bin,
                   self.api, p2p, operator, json.dumps(self.race_evidence()), self.clock_key(release)]
        with (self.run / "logs" / f"generate-{release.name}.log").open("ab") as log, \
             subprocess.Popen([*map(str, command)], env=environment(self.run), stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=log) as child:
            try:
                identity, _ = child.communicate(timeout=self.bounds.seconds("generate"))
            except BaseException:
                # On this signal it ends the programs that make the one-time keys. Only Linux would end them with a
                # founding that is killed at once.
                child.terminate()
                with contextlib.suppress(subprocess.TimeoutExpired):
                    child.wait(30)
                child.kill()
                raise
        for step in self.founding.glob("*.log"):  # The founding directory is deleted at the end.
            shutil.copy(step, self.run / "logs" / f"generate-{release.name}-{step.name}")
        require(child.returncode == 0, f"the genesis sequence failed, see logs/generate-{release.name}*.log")
        self.take_seats()
        return identity.decode().strip()

    def take_seats(self):
        """Move the keys with which the validators confirm results into their working directories, as the installer does."""
        for peer, role in enumerate(founding.SLUGS):
            (self.founding / "pq" / role / "pq-finality").rename(self.state(peer) / "pq-finality")

    def move_away(self, target: Path):
        """Keep the directory like the native coordinator does: one rename, no copy."""
        require(not self.children, "validators still run")
        target.parent.mkdir(parents=True, exist_ok=True)
        self.founding.rename(target)

    def restore(self, source: Path):
        clone(source, self.founding)
        self.read_port()

    def read_port(self):
        address = urllib.parse.urlsplit(self.client_table()["torii_url"])
        require(address.hostname == "127.0.0.1", "the client leaves this machine")
        self.api = address.port

    # Generated files

    def config(self, peer: int) -> Path:
        return self.root / f"peer{peer}.toml"

    def table(self, peer: int) -> dict:
        with self.config(peer).open("rb") as source:
            return tomllib.load(source)

    def client_table(self) -> dict:
        with (self.root / "client.toml").open("rb") as source:
            return tomllib.load(source)

    def state(self, peer: int) -> Path:
        return self.root / "state" / f"peer{peer}"

    def path(self, peer: int, section: str, key: str) -> Path:
        return (self.config(peer).parent / self.table(peer)[section][key]).resolve()

    def records(self, peer: int) -> Path:
        return self.path(peer, "sumeragi", "records_dir")

    def snapshots(self, peer: int) -> Path:
        """Generated Taira configs use the snapshot directory derived from the Kura store."""
        return self.path(peer, "kura", "store_dir") / "snapshot"

    def record_rows(self) -> dict:
        return {str(peer): manifest(self.records(peer)) for peer in PEERS}

    def journals(self) -> list[list[str]]:
        return [hash_journal(self.path(peer, "kura", "store_dir") / "blocks/canonical/blocks.hashes")
                for peer in PEERS]

    def marks(self) -> list[str]:
        return sorted(str(p.relative_to(self.root)) for peer in PEERS for mark in MARKS
                      for p in self.records(peer).glob(mark))

    def clean(self, phase: str):
        """No halt mark in a store and no accusation in the logs of this phase."""
        require(self.marks() == [], f"halt marks: {self.marks()}")
        for path in (self.run / "logs").glob(f"{phase}-peer*.log"):
            require(MISBEHAVIOUR not in path.read_text(errors="replace"), f"{path.name} reports misbehaviour")

    def citizens(self) -> dict:
        return json.loads((self.root / CITIZENS / "citizens.json").read_bytes())

    def citizen_client(self, index: int) -> Path:
        return self.root / CITIZENS / self.citizens()["citizens"][index]["client_config_file"]

    # Validators

    def signer(self, peer: int) -> int:
        """Stage the one-shot signer copy that the daemon consumes from descriptor 198."""
        folder = self.root / "runtime"
        found = [p for p in folder.glob(f"*/peer{peer}.private_key") if p.stat().st_size == SIGNER_BYTES]
        require(len(found) == 1, f"expected one runtime signer of peer {peer}")
        launch = found[0].with_suffix(".fd198")
        launch.unlink(missing_ok=True)
        descriptor = os.open(launch, os.O_RDWR | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        os.write(descriptor, found[0].read_bytes())
        os.fsync(descriptor)
        os.lseek(descriptor, 0, os.SEEK_SET)
        return descriptor

    def spawn(self, release: Release, peer: int):
        require(peer not in self.children, f"peer {peer} already runs")
        fresh = start_decision(self.state(peer), self.records(peer),
                               self.path(peer, "sumeragi", "installation_log"))
        # The first boot must see a pristine Kura store. The daemon creates its snapshot directory.
        with contextlib.suppress(OSError):
            os.fstat(SIGNER_FD)
            raise Refusal(f"descriptor {SIGNER_FD} is in use")
        source = self.signer(peer)
        try:
            os.dup2(source, SIGNER_FD, inheritable=True)
            with (self.run / "logs" / f"{self.phase}-peer{peer}.log").open("ab") as log:
                self.children[peer] = subprocess.Popen(
                    [release.bin / "iroha3d_taira", "--sora", "--config", self.config(peer), *fresh],
                    cwd=self.state(peer), stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                    env=environment(self.run, LOG_LEVEL="info"),
                    pass_fds=(SIGNER_FD,), start_new_session=True)
        finally:
            os.close(source)
            with contextlib.suppress(OSError):
                os.close(SIGNER_FD)

    def start(self, release: Release, phase: str, minimum: int = 1) -> dict:
        """Start all four at once, as the updater does, and wait until each one serves its tip."""
        self.phase = phase
        for peer in PEERS:
            self.spawn(release, peer)
        pids = {str(peer): child.pid for peer, child in self.children.items()}
        self.wait_height(minimum, "start")
        return {"release": release.name, "pids": pids,
                "commits": sorted({str(self.status(p).get("build", {}).get("git_commit_sha")) for p in PEERS})}

    def end(self, peers) -> dict:
        """Stop only own children. They stay unreaped until here, so a PID cannot be reused."""
        for peer in peers:
            if self.children[peer].poll() is None:
                self.children[peer].terminate()
        codes = {}
        for peer in peers:
            child = self.children.pop(peer)
            try:
                codes[str(peer)] = child.wait(WAIT["stop"] * self.bounds.patience)
            except subprocess.TimeoutExpired:
                child.kill()
                codes[str(peer)] = f"killed {child.wait(30)}"
        return codes

    def stop(self) -> dict:
        codes = self.end(sorted(self.children))
        busy = [p for p in range(self.api, self.api + 8) if listening(p)]
        require(not busy, f"ports still listen after the stop: {busy}")
        require(all(code == 0 for code in codes.values()), f"validators did not stop cleanly: {codes}")
        return codes

    def abandon(self):
        for child in self.others:
            if child.poll() is None:
                child.kill()
            child.wait()
        self.others.clear()
        if self.children:
            self.end(sorted(self.children))

    # Loopback reads

    def status(self, peer: int, path: str = "/status") -> dict:
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        request = urllib.request.Request(f"http://127.0.0.1:{self.api + peer}{path}",
                                         headers={"Accept": "application/json"})
        try:
            with opener.open(request, timeout=8) as response:
                return json.loads(response.read(2 << 20))
        except (OSError, ValueError):
            return {}

    def time_ready(self) -> bool:
        """Check the full Taira clock policy before submitting a governance transaction."""
        self.alive()
        for peer in PEERS:
            sample = self.status(peer, "/v1/time/now")
            if sample.get("enforcement_mode") != "reject" or sample.get("fallback") is not False:
                return False
            health = sample.get("health")
            checks = ("healthy", "min_samples_ok", "offset_ok", "confidence_ok")
            if not isinstance(health, dict) or not all(health.get(key) is True for key in checks):
                return False
            used, peers = sample.get("sample_count"), sample.get("peer_count")
            if type(used) is not int or type(peers) is not int or not 0 < used <= peers:
                return False
        return True

    def heights(self) -> list[int]:
        return [self.status(peer).get("blocks") or 0 for peer in PEERS]

    def alive(self):
        for peer, child in self.children.items():
            require(child.poll() is None,
                    f"peer {peer} ended with {child.returncode}, see logs/{self.phase}-peer{peer}.log")

    def wait_height(self, minimum: int, kind="settle") -> int:
        def reached():
            self.alive()
            rows = [self.status(peer).get("blocks") or 0 for peer in self.children]
            return min(rows) if rows and min(rows) >= minimum else None
        return self.bounds.until(kind, f"height {minimum} on every validator", reached)

    # Client commands

    def iroha(self, release: Release, client: Path, *arguments, expect=0, name="client") -> bytes:
        child = subprocess.run(
            [release.bin / "iroha", "--machine", "--config", client, "--fee-payer", "authority", *map(str, arguments)],
            cwd=client.parent, env=environment(self.run), stdin=subprocess.DEVNULL, capture_output=True,
            timeout=self.bounds.seconds("transaction"))
        with (self.run / "logs" / f"{name}.log").open("ab") as log:
            log.write(b"$ iroha " + " ".join(map(str, arguments)).encode() + b"\n"
                      + child.stdout + child.stderr + f"\nexit {child.returncode}\n".encode())
        if expect == 0:
            require(child.returncode == 0, f"iroha {' '.join(map(str, arguments[:3]))} failed, see logs/{name}.log")
            return child.stdout
        require(child.returncode != 0, f"iroha {' '.join(map(str, arguments[:3]))} was not refused")
        return child.stdout + child.stderr

    def balance(self, release: Release, account: str) -> str:
        """The payer has no grant to read another citizen's account. Query as its owner."""
        roster = self.citizens()
        clients = [row["client_config_file"] for row in roster["citizens"] if row["account_id"] == account]
        require(len(clients) == 1, "expected one citizen client for the balance owner")
        client = self.root / CITIZENS / clients[0]
        output = json.loads(self.iroha(release, client, "ledger", "asset", "get", "--definition",
                                       roster["citizenship_asset_id"], "--account", account))
        found = re.findall(r'"(?:value|quantity|amount)": ?"?([0-9.]+)', json.dumps(output))
        require(len(found) == 1, "the asset reply holds no single balance")
        return found[0]

    def pay(self, release: Release, to: str, quantity=1, payer=0) -> dict:
        """One application transaction: a transfer whose Applied result every validator serves."""
        before = Decimal(self.balance(release, to)) if payer == 0 and quantity == 1 else None
        height = max(self.heights())
        self.iroha(release, self.citizen_client(payer), "ledger", "asset", "transfer", "--definition",
                   self.citizens()["citizenship_asset_id"], "--account",
                   self.citizens()["citizens"][payer]["account_id"], "--to", to, "--quantity", quantity)
        reached = self.wait_height(height + 1)
        if before is not None:
            require(Decimal(self.balance(release, to)) == before + quantity, "the payment changed another amount")
        return {"applied": True, "height_before": height, "height_after": reached}

    def extend(self, release: Release, blocks: int) -> int:
        """An idle chain makes no block, so each step submits one transaction and waits for it."""
        target = min(self.heights()) + blocks
        for index in range(blocks * 2):
            if min(self.heights()) >= target:
                break
            self.iroha(release, self.citizen_client(0), "tx", "ping", "--msg", f"rehearsal-{index}")
        return self.wait_height(target)

    # Offline checks

    def probe(self, release: Release, peer: int, flags, config=None, snapshots=None, name="probe"):
        path = config or self.config(peer)
        with contextlib.ExitStack() as stack:
            if snapshots is not None:
                # Node configuration ignores environment overrides. Select the replay image
                # without editing the stopped validator's configuration or snapshot store.
                overlay = stack.enter_context(tempfile.NamedTemporaryFile(
                    mode="w", dir=self.run / "tmp", suffix=".toml", encoding="utf-8"))
                overlay.write(f"extends = {json.dumps(str(path), ensure_ascii=False)}\n"
                              f"[snapshot]\nstore_dir = {json.dumps(str(snapshots), ensure_ascii=False)}\n")
                overlay.flush()
                path = Path(overlay.name)
            child = subprocess.run(
                [release.bin / "iroha3d_taira", "--sora", "--config", path, *flags],
                cwd=self.state(peer), stdin=subprocess.DEVNULL, capture_output=True,
                env=environment(self.run), timeout=self.bounds.seconds("probe"))
        stem = self.run / "logs" / f"{name}{flags[0]}-peer{peer}"
        stem.with_suffix(".out").write_bytes(child.stdout)
        stem.with_suffix(".err").write_bytes(child.stderr)
        return child

    def report(self, release: Release, peer: int, flags, **options) -> dict:
        child = self.probe(release, peer, flags, **options)
        require(child.returncode == 0, f"{flags[0]} refused peer {peer}, see logs")
        return json.loads(child.stdout)

    def three_checks(self, release: Release, name: str) -> list[dict]:
        """Run the candidate's checks on all four stopped stores and prove that nothing changed."""
        before, rows = manifest(self.root), []
        for peer, journal in zip(PEERS, self.journals(), strict=True):
            rows.append(check_probes(
                self.report(release, peer, ["--check-config", "--json"], name=name),
                self.report(release, peer, ["--check-replay"], name=name),
                self.report(release, peer, ["--check-safety-record", "--check-config"], name=name), len(journal)))
        # Exercise the earlier image even when the tip snapshot required original execution.
        for peer in PEERS:
            snapshots = self.run / "early" / f"peer{peer}"
            require((snapshots / "current").is_file(), f"peer {peer} lost its earlier snapshot")
            result = self.probe(release, peer, ["--check-replay"], name=f"{name}-early", snapshots=snapshots)
            require(result.returncode == 0, f"earlier image replay refused peer {peer}, see logs")
            rows[peer]["early_start"] = early_replay_start(json.loads(result.stdout), rows[peer]["tip_height"],
                                                          result.stderr)
        require(len({row["early_start"]["source"] for row in rows}) == 1,
                "validators disagreed on the earlier snapshot's authority")
        empty = self.run / "tmp" / f"no-snapshot-{name}"
        empty.mkdir()
        full = self.report(release, 0, ["--check-replay"], snapshots=empty, name=name + "-genesis")
        check_replay(full, rows[0]["tip_height"])
        require(full["start"] == {"source": "genesis", "height": 0},
                "the candidate did not replay the history from genesis")
        require(changes(before, manifest(self.root)) == [], "an offline check changed a store")
        require(len({row["network_id"] for row in rows}) == 1, "the validators name different networks")
        return rows


# Cases ------------------------------------------------------------------------------------------

def preserved(before: list[str], after: list[str], minimum: int) -> dict:
    require(after[:len(before)] == before, "a block below the update changed")
    require(len(after) - len(before) >= minimum, f"fewer than {minimum} blocks after the update")
    return {"kept_blocks": len(before), "new_blocks": len(after) - len(before), "tip": after[-1]}


def run_former(net: Network, former: Release, evidence: Evidence, idle: float) -> dict[str, Path]:
    """Write the former store and take the two images of the qualification section."""
    images = {name: net.run / "images" / name for name in ("idle", "load")}
    with evidence.step("found the former network") as row:
        row["network_id"] = net.generate(former, net.operator_key(former))
        row.update(net.start(former, "former"))
        payee = net.citizens()["citizens"][1]["account_id"]
        row["payment"] = net.pay(former, payee)
        row["stop"] = net.stop()
        (net.run / "early").mkdir()
        for peer in PEERS:
            require((net.snapshots(peer) / "current").is_file(), f"peer {peer} wrote no snapshot at its stop")
            clone(net.snapshots(peer), net.run / "early" / f"peer{peer}")
    with evidence.step("take the idle image") as row:
        net.start(former, "former-again", len(net.journals()[0]))
        net.extend(former, 3)
        time.sleep(idle)
        net.stop()
        net.founding.parent.joinpath("images").mkdir()
        clone(net.founding, images["idle"])
        row["snapshots"] = all((net.snapshots(p) / "current").is_file() for p in PEERS)
        require(row["snapshots"], "a former validator has no snapshot")
        row["height"] = len(agreed_history(net.journals()))
    with evidence.step("take the image under load after a view change") as row:
        tip = len(agreed_history(net.journals()))
        net.start(former, "former-load", tip)
        net.end([3])

        def view_change():
            # The gauge shows only the current round, so look often while a block is pending.
            net.iroha(former, net.citizen_client(0), "tx", "ping", "--msg", "load", "--no-wait")
            for _ in range(30):
                net.alive()
                if any((net.status(peer).get("view_changes") or 0) > 0 for peer in net.children):
                    return True
                time.sleep(0.1)
            return False

        try:
            net.bounds.until("settle", "a view change", view_change, 1)
            row["view_change"] = True
        except Refusal:
            row["view_change"] = False
            evidence.leave_open("No view change was seen before the load image. Repeat with more --patience.")
        net.spawn(former, 3)
        net.wait_height(tip + 1, "start")
        load = subprocess.Popen([former.bin / "iroha", "--machine", "--config", net.citizen_client(0), "--fee-payer",
                                 "authority", "tx", "ping", "--msg", "burst", "--count", "40", "--no-wait"],
                                cwd=net.citizen_client(0).parent, env=environment(net.run), stdin=subprocess.DEVNULL,
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        net.others.append(load)
        time.sleep(3)
        net.stop()
        net.abandon()
        clone(net.founding, images["load"])
        row["heights"] = [len(journal) for journal in net.journals()]
        agreed_history(net.journals())
    net.move_away(net.run / "retired")
    for name, image in images.items():
        evidence.data.setdefault("images", {})[name] = manifest_digest(manifest(image / "network"))
    evidence.write()
    return images


def update(args, net: Network, evidence: Evidence, former: Release, candidate: Release):
    images = run_former(net, former, evidence, args.idle_seconds)
    for name, image in images.items():
        net.restore(image)
        before = agreed_history(net.journals())
        with evidence.step(f"{name}: three candidate checks on the copies") as row:
            row["validators"] = net.three_checks(candidate, name)
            if row["validators"][0]["early_start"]["source"] == "genesis":
                evidence.leave_open(f"The {name} image required signed-genesis replay on all four validators. "
                                    "Restoration from a certified keyed State was not exercised.")
            row["lane_record"] = any(v["records"] > 1 for v in row["validators"])
            if not row["lane_record"]:
                evidence.leave_open(f"The {name} image holds no lane record, so only global records were read.")
        with evidence.step(f"{name}: coordinated start on the candidate") as row:
            row.update(net.start(candidate, f"{name}-candidate", min(len(j) for j in net.journals())))
            row["payment"] = net.pay(candidate, net.citizens()["citizens"][1]["account_id"])
            net.extend(candidate, args.blocks)
            net.stop()
            middle = agreed_history(net.journals())
            row["history"] = preserved(before, middle, args.blocks)
            net.clean(f"{name}-candidate")
        with evidence.step(f"{name}: second coordinated start") as row:
            net.start(candidate, f"{name}-second", min(len(j) for j in net.journals()))
            net.extend(candidate, 3)
            net.stop()
            row["history"] = preserved(middle, agreed_history(net.journals()), 3)
            net.clean(f"{name}-second")
        if not args.same_record_format:
            with evidence.step(f"{name}: the former release refuses the newer records") as row:
                row.update(watch_refusal(net, former, f"{name}-back", args.idle_seconds))
        net.move_away(net.run / "used" / name)
    rollback(args, net, evidence, former, candidate, images["idle"])


def watch_refusal(net: Network, release: Release, phase: str, seconds: float) -> dict:
    """No validator may sign: every record stays byte-identical and no height grows."""
    records, before = net.record_rows(), agreed_history(net.journals())
    net.phase = phase
    for peer in PEERS:
        net.spawn(release, peer)
    time.sleep(seconds)
    ended = {str(peer): child.poll() for peer, child in net.children.items()}
    codes = net.end(list(PEERS))
    require(net.record_rows() == records, "a refused start changed a signing record")
    require(agreed_history(net.journals()) == before, "a refused start committed a block")
    text = [(net.run / "logs" / f"{phase}-peer{peer}.log").read_text(errors="replace") for peer in PEERS]
    named = ["the instance halted" in log and "SafetyRecordCorrupt" in log for log in text]
    require(all(code is not None or halt for code, halt in zip(ended.values(), named)),
            "a validator neither ended nor reported a corrupt record")
    return {"ended_alone": ended, "stopped": codes, "corrupt_record_named": named, "records_unchanged": True}


def rollback(args, net: Network, evidence: Evidence, former: Release, candidate: Release, image: Path):
    """A halted start leaves the way back open: the former release continues its unchanged store."""
    net.restore(image)
    original, history = manifest(net.root), agreed_history(net.journals())
    files = [p for peer in PEERS for p in sorted(net.records(peer).glob("*/*.record"))]
    with evidence.step("rollback: the candidate halts on changed records") as row:
        require(files, "the image holds no signing record")
        kept = {path: path.read_bytes() for path in files}
        for path, raw in kept.items():
            path.write_bytes(raw[:-1] + bytes([raw[-1] ^ 1]))
        for peer in PEERS:
            refusal = net.probe(candidate, peer, ["--check-safety-record", "--check-config"], name="corrupt")
            require(refusal.returncode != 0 and b"invalid Sumeragi safety record" in refusal.stderr,
                    f"the candidate did not identify the changed record of peer {peer}")
        row.update(watch_refusal(net, candidate, "corrupt-candidate", args.idle_seconds))
        for path, raw in kept.items():
            path.write_bytes(raw)
        row["files_changed_by_the_halted_start"] = changes(original, manifest(net.root))
    with evidence.step("rollback: the former release continues its store") as row:
        row.update(net.start(former, "rollback", len(history)))
        row["payment"] = net.pay(former, net.citizens()["citizens"][1]["account_id"])
        net.stop()
        row["history"] = preserved(history, agreed_history(net.journals()), 1)


def pre_cutover(args, net: Network, evidence: Evidence, candidate: Release):
    """Put four real stores from before the cutover where a working candidate network had its own."""
    stores = sorted(args.stores.glob("*/storage"))
    require(len(stores) == 4, f"expected four <validator>/storage below {args.stores}, found {len(stores)}")
    originals = [manifest(store) for store in stores]
    empty = net.run / "tmp" / "no-snapshot"
    empty.mkdir()
    with evidence.step("control: the same check accepts the candidate's own stores") as row:
        row["network_id"] = net.generate(candidate, net.operator_key(candidate))
        net.start(candidate, "control")
        net.pay(candidate, net.citizens()["citizens"][1]["account_id"])
        net.stop()
        for peer, journal in zip(PEERS, net.journals(), strict=True):
            own = net.report(candidate, peer, ["--check-replay"], snapshots=empty, name="control")
            require(own["outcome"] == "matched" and own["replayed_to"] == len(journal), "the control did not match")
    for peer, (store, before) in enumerate(zip(stores, originals, strict=True)):
        with evidence.step(f"pre-cutover validator {peer} is refused") as row:
            place = net.path(peer, "kura", "store_dir")
            place.rename(net.run / "tmp" / f"own-{peer}")
            clone(store, place)
            row["height"] = len(hash_journal(place / "blocks/canonical/blocks.hashes"))
            child = net.probe(candidate, peer, ["--check-replay"], snapshots=empty, name="pre")
            row.update(refused_history(child.returncode, child.stdout, child.stderr))
            row["changed_files"] = changes(before, manifest(place))
            require(row["changed_files"] == [], "a refused check changed the copied store")
    with evidence.step("the four original stores are unchanged") as row:
        require([manifest(store) for store in stores] == originals, "an original store changed")
        row["digests"] = [manifest_digest(rows) for rows in originals]
    if not all(row["typed_report"] for row in evidence.data["steps"] if "typed_report" in row):
        evidence.leave_open("The refusal has no typed report. taira_update.py would stop with a plain error at the "
                            "first validator, not with its unanimous decision and status 42.")
    evidence.leave_open("The daemon that wrote these stores was not started again. It needs a build of its commit.")


def replacement(args, net: Network, evidence: Evidence, former: Release, candidate: Release):
    with evidence.step("found and stop the old network") as row:
        public = net.operator_key(candidate)  # Of both networks.
        old_id = row["network_id"] = net.generate(former, public)
        row.update(net.start(former, "old"))
        row["payment"] = net.pay(former, net.citizens()["citizens"][1]["account_id"])
        net.stop()
        old, history = manifest(net.root), agreed_history(net.journals())
        archive = net.run / "rollback" / "state"
        net.move_away(archive)
        row["archive"] = manifest_digest(old)
    with evidence.step("found the replacement with an SCCP operator") as row:
        row["network_id"] = net.generate(candidate, public)
        require(row["network_id"] != old_id, "the replacement kept the old identity")
        operator = row["operator"] = net.citizens()["sccp_operator"]
        require(operator, "genesis names no SCCP operator")
        for peer in PEERS:
            report = net.report(candidate, peer, ["--check-config", "--json"], name="replacement")
            require(report["status"] == "ready"
                    and report["node_identity"]["network_id"] == row["network_id"], "a validator names another network")
        row.update(net.start(candidate, "replacement"))
    client = net.root / CITIZENS / "operator.client.toml"
    with evidence.step("fund the operator") as row:
        client.write_text(operator_client(net.citizen_client(0).read_text(), public, net.run / "operator/private.key"))
        client.chmod(0o600)
        row["payment"] = net.pay(candidate, operator, 200)
    propose_routes(args, net, evidence, candidate, client)
    with evidence.step("the replacement restarts with its route") as row:
        net.stop()
        first = agreed_history(net.journals())
        net.start(candidate, "replacement-again", len(first))
        net.extend(candidate, 1)
        row["route"] = activation_of(routes(net, candidate, client)[ETHEREUM_ROUTE])
        require(row["route"] is not None, "the route is missing after the restart")
        net.stop()
        row["history"] = preserved(first, agreed_history(net.journals()), 1)
    with evidence.step("rollback: the old validators continue their unchanged stores") as row:
        net.move_away(net.run / "replaced")
        archive.rename(net.founding)
        net.read_port()
        require(manifest(net.root) == old, "the archived network changed")
        row.update(net.start(former, "old-again", len(history)))
        row["payment"] = net.pay(former, net.citizens()["citizens"][1]["account_id"])
        net.stop()
        row["history"] = preserved(history, agreed_history(net.journals()), 1)


def routes(net: Network, release: Release, client: Path) -> dict:
    return {route["route_id"]: route for route in json.loads(net.iroha(release, client, "sccp", "routes"))}


def propose_routes(args, net: Network, evidence: Evidence, release: Release, client: Path):
    def propose(name: str, actions: list, by: Path, expect=0) -> bytes:
        net.bounds.until("start", "healthy network time on all four validators", net.time_ready)
        path = net.run / "tmp" / f"{name}.json"
        path.write_text(json.dumps(actions))
        return net.iroha(release, by, "sccp", "governance", "propose", "--actions", path, expect=expect, name=name)

    with evidence.step("only the operator registers a route") as row:
        known = routes(net, release, client)
        # Core registers this fifth route only under a founding selection that includes SCCP.
        row["founding_selection"] = FOUNDED_ROUTE in known
        require(row["founding_selection"], "genesis did not sign the SCCP founding selection")
        require(activation_of(known[ETHEREUM_ROUTE]) is None, "a fresh network already has a revision")
        info = json.loads(net.iroha(release, client, "sccp", "info"))
        action = registration(info, known[ETHEREUM_ROUTE]["network"], args.route_cap)
        (net.run / "logs/registration.json").write_text(json.dumps(action, indent=2) + "\n")
        refusal = propose("citizen-registration", [action], net.citizen_client(1), expect=1)
        row["citizen_refused_without_ballot"] = b"ParliamentBallotUnavailable" in refusal
        require(row["citizen_refused_without_ballot"], "the citizen was refused for another reason")
        propose("operator-registration", [action], client)
        net.wait_height(max(net.heights()))
        row["activation"] = activation_of(routes(net, release, client)[ETHEREUM_ROUTE])
        require(row["activation"] == "staged", "the registered revision is not staged")
    activate = [{"action": "activate_revision", "payload": {"network": action["payload"]["network"], "revision": 1}}]
    if args.light_client_actions is None:
        with evidence.step("activation is refused without a source light client") as row:
            refusal = propose("activation", activate, client, expect=1)
            row["light_client_named"] = b"light client is not usable" in refusal
            require(row["light_client_named"], "activation was refused for another reason")
        evidence.leave_open("Route activation was not shown. It needs --light-client-actions with a recent Ethereum "
                            "bootstrap, which only a connection to that chain can produce.")
        return
    with evidence.step("the operator activates the route") as row:
        propose("light-client", json.loads(args.light_client_actions.read_bytes()), client)
        propose("activation", activate, client)
        net.wait_height(max(net.heights()))
        row["activation"] = activation_of(routes(net, release, client)[ETHEREUM_ROUTE])
        require(row["activation"] == "bidirectional", "the revision is not active")


# Entry ------------------------------------------------------------------------------------------

def parse(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cases = parser.add_subparsers(dest="case", required=True)
    shared = argparse.ArgumentParser(add_help=False)
    shared.add_argument("--candidate-bin", type=Path, required=True)
    shared.add_argument("--run", type=Path, required=True, help="new absolute directory for this run")
    shared.add_argument("--max-minutes", type=float, default=45, help="limit of the whole run")
    shared.add_argument("--patience", type=float, default=1, help="factor for every single wait")
    shared.add_argument("--idle-seconds", type=float, default=60)
    shared.add_argument("--keep", action="store_true", help="keep generated networks, keys and programs")
    old = argparse.ArgumentParser(add_help=False)
    old.add_argument("--former-bin", type=Path, required=True)
    old.add_argument("--former-scripts", type=Path, default=SCRIPTS, help="scripts/ of the former release")
    one = cases.add_parser("update", parents=[shared, old])
    one.add_argument("--blocks", type=int, default=20)
    one.add_argument("--same-record-format", action="store_true",
                     help="the former release already contains c5e1747de8 and can read the new records")
    two = cases.add_parser("pre-cutover", parents=[shared])
    two.add_argument("--stores", type=Path, required=True, help="directory with four <validator>/storage")
    three = cases.add_parser("replacement", parents=[shared, old])
    three.add_argument("--route-cap", type=int, default=1_000_000_000, help="wrapped supply cap in Taira units")
    three.add_argument("--light-client-actions", type=Path, help="prepared InitializeLightClient action file")
    return parser.parse_args(argv)


def interrupted(number, _frame):
    raise KeyboardInterrupt(f"signal {number}")


def main(argv=None) -> int:
    args = parse(argv)
    os.umask(0o077)
    require(args.run.is_absolute() and args.run.parent.resolve() == args.run.parent
            and not os.path.lexists(args.run), "--run must be a new absolute path without links")
    signal.signal(signal.SIGTERM, interrupted)
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    wanted = 10240 if hard == resource.RLIM_INFINITY else min(10240, hard)
    if soft < wanted:
        resource.setrlimit(resource.RLIMIT_NOFILE, (wanted, hard))
    args.run.mkdir(mode=0o700)
    for name in ("logs", "tmp", "home"):
        (args.run / name).mkdir()
    # The imported genesis sequence passes this process's environment to its native programs.
    kept = {key: os.environ[key] for key in ("LANG",) if key in os.environ}
    os.environ.clear()
    os.environ.update(environment(args.run), **kept)
    evidence = Evidence(args.run, args.case)
    evidence.leave_open(f"The one-time keys (XMSS) had depth {XMSS_DEPTH} in place of {founding.XMSS_DEPTH}. "
                        "This run proves nothing about the duration of a founding.")
    evidence.leave_open("The evidence of the race steps was made up for this run.")
    net = Network(args.run, Bounds(args.max_minutes, args.patience))
    try:
        candidate = Release("candidate", args.candidate_bin, args.run, SCRIPTS)
        evidence.data["programs"] = {"candidate": candidate.facts}
        if args.case == "pre-cutover":
            pre_cutover(args, net, evidence, candidate)
        else:
            former = Release("former", args.former_bin, args.run, args.former_scripts.resolve(strict=True))
            evidence.data["programs"]["former"] = former.facts
            (update if args.case == "update" else replacement)(args, net, evidence, former, candidate)
        evidence.data["accepted"] = True
    except (Exception, KeyboardInterrupt) as error:
        evidence.data["failure"] = f"{type(error).__name__}: {error}"
        (args.run / "logs/failure.txt").write_text(traceback.format_exc())
    finally:
        net.abandon()
        evidence.data["ended"] = time.strftime("%FT%TZ", time.gmtime())
        if not args.keep:
            # Every path below was created by this run. Private keys go with the networks.
            for name in ("found", "early", "images", "used", "retired", "replaced", "rollback", "operator",
                         "bin", "tmp", "home"):
                shutil.rmtree(args.run / name, ignore_errors=True)
        evidence.write()
    print(f"{'accepted' if evidence.data['accepted'] else 'failed'}: {evidence.path}")
    for text in evidence.data["open"]:
        print(f"open: {text}")
    return 0 if evidence.data["accepted"] else 1


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Refusal as error:
        raise SystemExit(f"taira_local_rehearsal: {error}") from None
