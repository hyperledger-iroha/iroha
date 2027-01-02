#!/usr/bin/env python3
"""Exercise fresh Taira assembly using isolated executable fixtures, with no live node."""
import contextlib
import io
import itertools
import json
import os
from pathlib import Path
import re
import stat
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import taira_constants as constants
import taira_deploy_genesis as genesis

OVH_ORIGINS = tuple(f"https://reset-{index}.sorafs.taira.sora.org/" for index in range(1, 5))


# Run the real subprocess boundary, including umask, argv, separate credentials
# and read-only inherited descriptors. The fixtures have no networking code.
NATIVE = r'''
import fcntl, json, os, sys
from pathlib import Path
args = sys.argv[1:]
def arg(name):
    return args[args.index(name) + 1]
def path(name):
    return Path(arg(name))
def touch(p, value="fixture", mode=0o600):
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(value)
    p.chmod(mode)
def identity(digit):
    return identities[digit]
def parameter(name, payload):
    return {name: dict(id=name, payload=payload)}
assert os.umask(0o077) == 0o077
if args[0] in ("enroll", "pins"):
    # Each validator works in a folder of its own, and there only.
    role, out = Path.cwd().name, Path.cwd().parents[1]
    folder = out / "pq" / role / "pq-finality"
    assert Path.cwd() == folder.parent and Path(sys.argv[0]).name == "iroha3d_taira" and arg("--network-id") == identity("3")
    if args[0] == "enroll":
        assert arg("--genesis-authority") == "public-genesis-key" and arg("--validator") == voters[int(role[-1]) - 1]
        for part in ("", "custody", "export"):
            (folder / part).mkdir()
        touch(folder / "custody/execution.seed", "private-seat")
        touch(folder / "export/enrollment.norito", role)
    else:
        assert path("--genesis") == out / "network/genesis.signed.nrt" and args.count("--enrollment") == 4
        touch(folder / "pins.norito", "the four public keys")
    sys.exit()
assert "--seed" not in args and "--seed-hex" not in args
alternate = Path("alternate-ports").exists()
base, p2p = (28880, 25337) if alternate else (8080, 1337)
assert "prepare-runtime-clients" in args or "--staging-root" not in args
with Path("commands").open("a") as lines:
    print(json.dumps(args), file=lines)
if args[:2] == ["taira", "inrou-workspace"]:
    target = path("--output-dir")
    assert not target.exists()
    for flag, name in zip(["--kernel", "--rootfs", "--initrd"], ["vmlinux", "rootfs.ext4", "initrd.img"]):
        touch(target / "inrou/x86_64" / name, path(flag).read_text())
    for name in ("container_manifest.json", "service_manifest.json", "bundle.tgz"):
        touch(target / name)
elif args[:2] == ["sora-network", "generate"]:
    network = path("--out-dir")
    assert arg("--profile") == "nexus" and arg("--peers") == "4" and "--mldsa-validators" in args
    assert arg("--block-cadence-ms") == "4000"
    assert arg("--bind-host") == arg("--public-host") == "127.0.0.1"
    assert int(arg("--base-api-port")) == base and int(arg("--base-p2p-port")) == p2p
    touch(network / "genesis.expected_hash", identity("1") + "\n")
    touch(network / "runtime/onboarding.token", "private-token")
    touch(network / "genesis.public_key", "public-genesis-key\n")
    for i in range(4):
        touch(network / f"runtime/peer{i}/sccp-fixture/private")
        touch(network / f"runtime/peer{i}/sccp-fixture.json", json.dumps(dict(key=f"{i}" * 96, validator=voters[i])))
        touch(network / f"peer{i}.toml", f'public_key = "{voters[i]}"\n[sumeragi]\nrole = "validator"\n'
                                         f'[torii.da_ingest]\nmanifest_store_dir = "manifests"\n'
                                         f'[torii]\naddress = "private-peer-{i}"\n'
                                         '[queue]\ncapacity = 20000\ncapacity_per_user = 20000\ntransaction_time_to_live_ms = 600000\n'
                                         '[nexus.governance.modules.parliament]\nmodule_type = "parliament_sortition_jit"\n')
elif "seat-parliament" in args:
    assert arg("--config") == str(path("--localnet-dir") / "client.toml")
    operator = Path("bridge-operator")
    assert ("--sccp-operator-public-key" in args) == operator.exists()
    if operator.exists():
        assert arg("--sccp-operator-public-key") == operator.read_text()
    touch(Path("seated"))
    clock = dict(block_cadence_ms=4000, payload_retry_interval_ms=5000)
    touch(path("--localnet-dir") / "genesis.json", json.dumps(dict(
        crypto_admission_policy=dict(allowed_algorithms=algorithms),
        transactions=[dict(parameters=dict(sumeragi=clock, custom={
            **parameter("sumeragi_lane_policy", dict(lane_params=clock)),
            **parameter("sumeragi_npos_parameters", dict(max_validators=4, min_self_bond="5000000")), **parameter("sccp_outbound_seats_v1", [
                dict(key=f"{i}" * 96, proof_of_possession=f"{i}" * 192, validator=key) for i, key in enumerate(voters)])})),
            dict(topology=[dict(peer=key) for key in voters])])))
elif args[:2] == ["xmss", "enroll"]:
    assert Path("seated").exists() and arg("--tree-depth") == "24"
    seat = voters.index(arg("--validator-public-key"))
    issuer = path("--issuer-dir")
    assert issuer == Path.cwd() / f"xmss/taira-validator-{seat+1}/xmss-issuer-v1" and not issuer.exists()
    issuer.mkdir()
    (issuer / "issuer.seed").write_text("private-one-time-seed")
    print("private-enrollment-detail", file=sys.stderr)
    print(json.dumps(dict(validator=voters[seat], xmss_key_hex=f"{seat}" * 80)))
elif args[:2] == ["genesis", "sign"]:
    assert Path("seated").exists()
    assert arg("--replace-expected-hash") == identity("1")
    assert "--fresh-sccp-reset-nonce" in args
    assert path("--sccp-reset-history") == Path.cwd() / "sccp-reset-history"
    assert path("--bound-manifest-out") == Path(args[2])
    for flag in ("--out-file", "--nexus-context-output"):
        touch(path(flag))
    document = json.loads(path("--bound-manifest-out").read_text())
    document["transactions"][0]["parameters"]["custom"].update(parameter("sumeragi_xmss_v1", "".join(
        row["xmss_key_hex"] for row in sorted(json.loads(arg("--xmss-roster")), key=lambda row: row["validator"]))))
    touch(path("--bound-manifest-out"), json.dumps(document))
    if not Path("stale").exists():
        touch(path("--expected-hash-out"), identity("3") + "\n")
elif args[0] == "keys":
    assert arg("--algorithm") == "ed25519"
    for name in ("public.key", "private.key"):
        touch(path("--out-dir") / name)
elif "prepare-public-inputs" in args:
    assert path("--canary-public-key").is_file()
    record = {"schema":"iroha.taira.public-reset.public-inputs.v1","network_id":identity("3"),
              "genesis_hash":("5" if Path("wrong-hash").exists() else "3") * 64}
    touch(path("--output-dir") / "public-inputs.json", json.dumps(record), 0o644)
    print(json.dumps(record))
elif "prepare-runtime-clients" in args:
    assert (path("--public-inputs-dir") / "public-inputs.json").is_file()
    assert (path("--canary-key-dir") / "private.key").is_file()
    directory = path("--output-dir")
    if alternate:
        assert path("--staging-root") == Path.cwd()
        assert int(arg("--staging-api-base-port")) == base and int(arg("--staging-p2p-base-port")) == p2p
    else:
        assert "--staging-root" not in args
    rows = []
    for i in range(1, 5):
        probe = f"http://127.0.0.1:{base + i - 1}/"
        origin = probe if alternate else f"https://taira-validator-{i}.sora.org/"
        touch(directory / f"validator-client-{i}.toml", "private-client-" + origin)
        rows.append(dict(slug=f"taira-validator-{i}", peer_id=f"peer{i}", account_id=f"validator{i}",
                         probe_origin=probe, torii_origin=origin))
    if Path("duplicate").exists():
        rows[-1]["peer_id"] = "peer1"
    if Path("wrong-probe").exists():
        rows[-1]["probe_origin"] = rows[0]["probe_origin"]
    touch(directory / "validator-clients.json", json.dumps(rows))
    touch(directory / "runtime-client.toml", "private-client-" + (
        rows[0]["probe_origin"] if alternate else "https://reset.sorafs.taira.sora.org/"))
    touch(directory / "faucet-policy.json")
elif "client-config-rebase" in args:
    assert arg("--expected-network-id") == arg("--network-id") == identity("3")
    source, target = path("--config-source-path"), path("--output")
    assert source.parent == Path.cwd() / "clients"
    assert target == Path.cwd() / "public-clients" / source.name and not target.exists()
    fd = int(arg("--config-fd"))
    assert fcntl.fcntl(fd, fcntl.F_GETFL) & os.O_ACCMODE == os.O_RDONLY
    assert os.path.samestat(os.fstat(fd), source.stat())
    assert os.read(fd, 1024) == ("private-client-" + arg("--expected-torii-url")).encode()
    if Path("fail-rebase").exists():
        sys.exit("private-client-detail")
    touch(target, "private-client-" + arg("--torii-url"))
elif "operator-keygen" in args:
    touch(path("--private-key-file"), "private-operator")
    print(json.dumps({"schema":"iroha.taira.public-reset.operator-key.v1",
                      "path":arg("--private-key-file"), "public_key":"public-operator"}))
elif "materialize-validator-config" in args:
    index = int(arg("--validator")[-1]) - 1
    config = os.read(int(arg("--config-fd")), 8192).decode()
    assert f'address = "private-peer-{index}"\n' in config
    assert arg("--network-id") == identity("3")
    assert arg("--torii-bind-address") == f"127.0.0.1:{base + index}"
    assert arg("--operator-public-key") == "public-operator"
    assert arg("--genesis-file") == f"/data/taira-kusd/srv/taira/taira-validator-{index+1}/releases/{'a'*40}/genesis/genesis.json"
    if Path("lost-setting").exists() and index == 3:
        config = config.replace("2560000000", "512000000")
    if Path("lost-disk-limit").exists() and index == 3:
        config = config.replace("source_storage_budget_bytes = 3221225472\n", "")
    if Path("lost-one-time-keys").exists() and index == 3:
        config = config.replace("taira-validator-4/xmss-issuer-v1", "taira-validator-3/xmss-issuer-v1")
    if Path("open-sccp-folder").exists():
        Path("outbound/taira-validator-4").chmod(0o750)
    if Path("lost-sccp-key").exists() and index == 3:
        config = config.replace("outbound/taira-validator-4", "outbound/taira-validator-3")
    if Path("lost-queue").exists() and index == 3:
        config = config.replace("capacity_per_user = 256", "capacity_per_user = 20000")
    if Path("lost-governance").exists() and index == 3:
        config = config.replace('default_module = "parliament"\n', "")
    touch(path("--output"), config)
elif "inrou-stage" in args:
    assert arg("--mode") == "deploy" and "--json" in args
    expected = "public-clients" if alternate else "clients"
    assert path("--config") == Path.cwd() / expected / "runtime-client.toml"
    assert path("--config").read_text() == "private-client-" + ("https://taira.sora.org:9445/" if alternate else "https://reset.sorafs.taira.sora.org/")
    assert [args[i+1] for i, a in enumerate(args) if a == "--placement-target"] == [
        f"validator{i},peer{i}" for i in range(1,5)]
    assert sorted(p.name for p in path("--bind-validator-config-dir").iterdir()) == [
        f"peer{i}.toml" for i in range(4)]
    if Path("fail-stage").exists():
        sys.exit("private-staging-detail")
    touch(path("--stage-dir") / "receipt.json")
elif "prepare-validator-units" in args:
    assert path("--source-manifest") == Path.cwd() / "source-manifest.json"
    assert path("--network-dir") == Path.cwd() / "network"
    assert path("--import-root") == Path(sys.argv[0]).parents[2]
    assert path("--output-dir").name == "units-initial"
    for i in range(1,5):
        touch(path("--output-dir") / f"taira-kusd-validator-{i}.service", mode=0o644)
else:
    sys.exit("unrecognized command")
'''


OPERATOR = "ed0120" + "A" * 64
# The seats do not follow the order of the keys, as in a real network.
VOTERS = ["ee01a00f" + digit * 3904 for digit in "3142"]


class FreshGenesisTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name).resolve()
        self.workspace = root / "taira-inrou-canary"
        self.assets = root / "taira-inrou-assets"
        self.assets.mkdir(mode=0o700)
        for name in ("vmlinux-x86_64", "rootfs-x86_64.ext4", "initrd-x86_64.img"):
            (self.assets / name).write_text(name)
            (self.assets / name).chmod(0o600)
        runtime = root / "taira-public-reset"
        self.out = runtime / "run"
        self.out.mkdir(mode=0o700, parents=True)
        self.manifest = self.out / "source-manifest.json"
        self.manifest.write_text("{}")
        self.manifest.chmod(0o600)
        self.commit = "a" * 40
        imported = runtime / f"release-import-{self.commit}-{'b' * 64}"
        imported.mkdir(mode=0o700)
        self.bins = imported / "artifacts/bin"
        self.bins.mkdir(parents=True)
        ids = {digit: constants.network_id_from_genesis_hash(digit * 64) for digit in "13"}
        for name in ("kagami", "iroha", "iroha3d_taira"):
            tool = self.bins / name
            tool.write_text(f"#!{sys.executable}\nidentities = {ids!r}\nalgorithms = {genesis.SIGNING_ALGORITHMS!r}\n"
                            f"voters = {VOTERS!r}\n{NATIVE}")
            tool.chmod(0o755)
        self.enterContext(patch.multiple(genesis, RUNTIME_ROOT=runtime, INROU_CANARY=self.workspace,
                                         INROU_ASSETS=self.assets,
                                         # `taira_kusd/test_founding.py` tests what these do.
                                         BRIDGE_FOUNDATION=("runtime_sccp_fixture_foundation_v1", ("--sccp-fixture",)),
                                         BRIDGE_SELECTION="5" * 64,
                                         OUTBOUND_KEYS=("runtime/peer{index}/sccp-fixture", "sccp_fixture_dir",
                                                        "runtime/peer{index}/sccp-fixture.json"),
                                         _give_first_permissions=lambda *args: None,
                                         _require_first_permissions=lambda *args: None,
                                         _require_money=lambda manifest: None,
                                         CLOCK_KEY="ed0120" + "7B" * 32,
                                         clock_account=lambda iroha: "clock", _race_steps=lambda: [], _plan_races=lambda *args: {},
                                         _check_race_fees=lambda *args: None, _require_races=lambda *args: None,
                                         _require_bridges=lambda manifest: None))
        (self.out / "bridge-operator").write_text(OPERATOR)
        self.progress = self.enterContext(contextlib.redirect_stderr(io.StringIO()))

    def prepare(self, **options):
        return genesis.prepare_genesis(self.out, self.bins, self.commit, self.workspace, self.manifest,
                                       **{"sccp_operator": OPERATOR, **options})

    def test_signed_native_flow_and_the_four_seats(self):
        bundle = self.prepare()
        self.assertEqual(bundle["qualification_scope"], "full_inrou")
        self.assertEqual(len(bundle["validator_clients"]), 4)
        self.assertEqual(len(bundle["validator_configs"]), 4)
        self.assertEqual(Path(bundle["onboarding_token"]).read_text(), "private-token")
        self.assertNotIn("private-token", json.dumps(bundle))
        self.assertNotIn("private-operator", json.dumps(bundle))
        self.assertNotIn("private-seat", json.dumps(bundle))
        units = bundle["initial_units"]
        self.assertEqual([Path(unit).name for unit in units],
                         [f"{role.replace("taira-validator-", "taira-kusd-validator-")}.service" for role in constants.SLUGS])
        self.assertTrue(all(stat.S_IMODE(Path(unit).stat().st_mode) == 0o644 for unit in units))
        # The exact places where the installer looks for the keys of the validators.
        self.assertEqual([(row["validator"], row["source_path"]) for row in bundle["seats"]],
                         [(role, str(self.out / f"pq/{role}/pq-finality")) for role in constants.SLUGS])
        self.assertEqual(bundle["seats"], genesis.seat_rows(self.out))
        calls = [json.loads(line) for line in (self.out / "commands").read_text().splitlines()]
        self.assertFalse(any("client-config-rebase" in call for call in calls))
        self.assertFalse((self.out / "public-clients").exists())
        self.assertEqual(calls[0][:2], ["taira", "inrou-workspace"])
        self.assertEqual(calls[1][calls[1].index("--chain-id") + 1], constants.CHAIN_ID)
        with self.assertRaisesRegex(ValueError, "new runtime directory"):
            self.prepare()

    def test_every_finished_config_has_the_settings(self):
        configs = self.prepare()["validator_configs"]
        self.assertEqual([Path(path).relative_to(self.out).as_posix() for path in configs],
                         [f"configs/peer{index}.toml" for index in range(4)])
        for index, path in enumerate(configs):
            self.assertEqual(tomllib.loads(Path(path).read_text())["torii"], dict(
                query_fanout_max_retained_bytes=2_560_000_000, attachments_global_max_bytes=2**28,
                zk_prover_reports_max_bytes=2**26, address=f"private-peer-{index}", da_ingest=dict(
                    source_storage_budget_bytes=3 * 2**30, stream_storage_budget_bytes=3 * 2**29, manifest_store_dir="manifests")))
            self.assertEqual(tomllib.loads(Path(path).read_text())["sumeragi"], dict(
                role="validator", xmss_issuer_dir=str(self.out / f"xmss/taira-validator-{index+1}/xmss-issuer-v1"),
                sccp_fixture_dir=str(self.out / f"outbound/taira-validator-{index+1}")))
            self.assertEqual(tomllib.loads(Path(path).read_text())["nexus"], dict(governance=dict(
                default_module="parliament", modules=dict(parliament=dict(module_type="parliament_sortition_jit")))))
            self.assertEqual(tomllib.loads(Path(path).read_text())["queue"], dict(
                capacity=1024, capacity_per_user=256, transaction_time_to_live_ms=600000))
            self.assertEqual(tomllib.loads(Path(path).read_text())["zk"], dict(fastpq=dict(producer=dict(worker_threads=1))))
            self.assertEqual(stat.S_IMODE(Path(path).stat().st_mode), 0o600)

    def test_the_programs_are_asked_for_exactly_the_commands_that_a_founding_runs(self):
        """Otherwise the early question could pass, and a later step stop the founding all the same."""
        def shape(words):
            words = [str(word) for word in words]
            start = {"--config": 2, "--machine": 1}.get(words[0], 0)
            name = tuple(itertools.takewhile(re.compile("[a-z][a-z-]*").fullmatch, words[start:]))
            return name, {word for word in words if word.startswith("--")}
        ran = {}
        for alternate in (False, True):
            self.setUp()
            if alternate:
                (self.out / "alternate-ports").touch()
            self.prepare(public_origins=OVH_ORIGINS, **(dict(base_port=28880) if alternate else {}))
            for line in (self.out / "commands").read_text().splitlines():
                name, options = shape(json.loads(line))
                ran.setdefault(name, set()).update(options)
        listed = dict(shape(command[1:]) for command in genesis.native_commands(self.bins, "network"))
        # `taira_kusd/test_founding.py` runs these five.
        for name in (("tools", "address", "convert"), ("enroll",), ("pins",), *(words[1:] for words in genesis.COMMANDS.values())):
            self.assertNotIn(name, ran)
            listed.pop(name)
        self.assertEqual(ran, listed)

    def test_a_finished_config_that_lost_a_setting_stops_the_founding(self):
        """The last check before anything leaves for the validators. Each setting belongs to one validator or to all."""
        for planted, name in (("lost-setting", "torii.query_fanout_max_retained_bytes = 2560000000"),
                              ("lost-disk-limit", "torii.da_ingest.source_storage_budget_bytes = 3221225472"),
                              ("lost-one-time-keys", "sumeragi.xmss_issuer_dir = .*/taira-validator-4/"),
                              ("lost-sccp-key", "sumeragi.sccp_fixture_dir = .*/taira-validator-4"),
                              ("lost-queue", "queue.capacity_per_user = 256"),
                              ("lost-governance", 'nexus.governance.default_module = "parliament"')):
            with self.subTest(planted):
                self.setUp()
                (self.out / planted).touch()
                with self.assertRaisesRegex(ValueError, "^peer3.toml must have " + name):
                    self.prepare()
                self.assertTrue((self.out / "configs").exists())
                self.assertFalse((self.out / "units-initial").exists())

    def test_an_sccp_key_that_others_could_read_stops_the_founding(self):
        (self.out / "open-sccp-folder").touch()
        with self.assertRaisesRegex(ValueError, "expected a direct owner-only directory at .*/outbound/taira-validator-4$"):
            self.prepare()
        self.assertFalse((self.out / "units-initial").exists())

    def test_the_private_keys_of_the_validators_go_nowhere(self):
        bundle = self.prepare()
        calls = [json.loads(line) for line in (self.out / "commands").read_text().splitlines()]
        for call in calls:
            if call[:2] != ["xmss", "enroll"]:
                self.assertNotIn(str(self.out / "xmss"), " ".join(call))
                self.assertNotIn(str(self.out / "outbound"), " ".join(call))
        for private in ("xmss", "outbound", "private-one-time-seed", "private-enrollment-detail"):
            self.assertNotIn(private, json.dumps(bundle))
        kept = [path.relative_to(self.out) for path in self.out.rglob("*")
                if path.is_file() and b"private-one-time-seed" in path.read_bytes()]
        self.assertEqual(sorted(map(str, kept)), [f"xmss/{role}/xmss-issuer-v1/issuer.seed" for role in constants.SLUGS])

    def test_the_folders_of_a_broken_attempt_are_never_used_again(self):
        for name in ("xmss", "outbound"):
            (self.out / name).mkdir()
            with self.subTest(name), self.assertRaisesRegex(ValueError, "new runtime directory"):
                self.prepare()
            (self.out / name).rmdir()
        self.assertFalse((self.out / "commands").exists())

    def test_nothing_is_founded_without_the_bridge_operator(self):
        with self.assertRaisesRegex(ValueError, "needs the public key of the SCCP operator"):
            self.prepare(sccp_operator=None)
        self.assertFalse((self.out / "network").exists())

    def test_ovh_slots_rebase_public_clients_without_mutating_native_bundle(self):
        (self.out / "alternate-ports").touch()
        with patch.object(genesis, "_stage_inrou", wraps=genesis._stage_inrou) as stage:
            bundle = self.prepare(base_port=28880, public_origins=OVH_ORIGINS)
        original, projected = self.out / "clients", self.out / "public-clients"
        manifest = Path(bundle["validator_clients_file"])
        runtime = Path(bundle["runtime_client"])
        self.assertEqual(manifest, projected / "validator-clients.json")
        self.assertEqual(runtime, projected / "runtime-client.toml")
        stage.assert_called_once_with(self.out, self.bins / "iroha", self.workspace, runtime, manifest)
        self.assertEqual(stat.S_IMODE(projected.stat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE(manifest.stat().st_mode), 0o600)
        self.assertEqual((original / runtime.name).read_text(), "private-client-http://127.0.0.1:28880/")
        rows = json.loads(manifest.read_bytes())
        source_rows = json.loads((original / manifest.name).read_bytes())
        for i, origin in enumerate(OVH_ORIGINS):
            probe = f"http://127.0.0.1:{28880 + i}/"
            self.assertEqual(source_rows[i]["torii_origin"], probe)
            self.assertEqual(source_rows[i]["probe_origin"], probe)
            self.assertEqual(rows[i], dict(source_rows[i], torii_origin=origin))
            client = Path(bundle["validator_clients"][i])
            self.assertEqual(client, projected / f"validator-client-{i+1}.toml")
            self.assertEqual(client.read_text(), "private-client-" + origin)
            self.assertEqual((original / client.name).read_text(), "private-client-" + probe)
        commands = (self.out / "commands").read_text()
        self.assertEqual(commands.count('"client-config-rebase"'), 5)
        self.assertNotIn("private-client-", commands + json.dumps(bundle))

    def test_route_only_change_retains_public_runtime_client(self):
        bundle = self.prepare(public_origins=list(OVH_ORIGINS))
        self.assertEqual(Path(bundle["runtime_client"]), self.out / "clients/runtime-client.toml")
        self.assertEqual((self.out / "commands").read_text().count('"client-config-rebase"'), 4)
        rows = json.loads(Path(bundle["validator_clients_file"]).read_bytes())
        self.assertEqual([row["torii_origin"] for row in rows], list(OVH_ORIGINS))
        self.assertEqual(rows[3]["probe_origin"], "http://127.0.0.1:8083/")

    def test_alternate_slots_default_to_native_public_origins(self):
        (self.out / "alternate-ports").touch()
        bundle = self.prepare(base_port=28880)
        rows = json.loads(Path(bundle["validator_clients_file"]).read_bytes())
        self.assertEqual(tuple(row["torii_origin"] for row in rows), genesis.DEFAULT_ORIGINS)

    def test_invalid_slots_or_public_origins_fail_before_generation(self):
        for port in (0, True, 65533, 1334, 8081, 8085, 25337):
            with self.subTest(port=port), self.assertRaisesRegex(ValueError, "Torii ports"):
                self.prepare(base_port=port)
        for origins in (OVH_ORIGINS[:3], OVH_ORIGINS[:2] * 2,
                        (*OVH_ORIGINS[:3], "http://127.0.0.1:28883/"),
                        (*OVH_ORIGINS[:3], "https://user@taira.sora.org/")):
            with self.subTest(origins=origins), self.assertRaisesRegex(ValueError, "public HTTPS"):
                self.prepare(public_origins=origins)
        self.assertFalse((self.out / "commands").exists())

    def test_inconsistent_generated_probe_never_rebases(self):
        (self.out / "wrong-probe").touch()
        with self.assertRaisesRegex(ValueError, "client routes"):
            self.prepare(public_origins=OVH_ORIGINS)
        self.assertFalse((self.out / "public-clients").exists())

    def test_rebase_failure_stops_before_manifest_or_stage(self):
        (self.out / "fail-rebase").touch()
        with self.assertRaisesRegex(RuntimeError, "rebase-validator-client-1 failed") as error:
            self.prepare(public_origins=OVH_ORIGINS)
        self.assertNotIn("private-client-detail", str(error.exception))
        self.assertFalse((self.out / "public-clients/validator-clients.json").exists())
        self.assertFalse((self.out / "inrou-stage").exists())

    def test_existing_workspace_is_untouched_without_asset_sources(self):
        genesis._workspace(self.out, self.bins / "iroha", self.workspace)
        existing = self.workspace / "bundle.tgz"
        before = existing.stat()
        self.assets.rename(self.assets.with_name("removed"))
        self.prepare()
        self.assertTrue(os.path.samestat(before, existing.stat()))
        self.assertEqual((self.out / "commands").read_text().count('"inrou-workspace"'), 1)

    def test_missing_or_untrusted_guest_avoids_genesis(self):
        (self.assets / "vmlinux-x86_64").unlink()
        with self.assertRaises(FileNotFoundError):
            self.prepare()
        self.workspace.symlink_to(self.assets)
        with self.assertRaisesRegex(ValueError, "owner-only directory"):
            self.prepare()
        self.assertFalse((self.out / "commands").exists())

    def test_preexisting_secrets_and_unbound_import_stop_before_generation(self):
        with self.assertRaisesRegex(ValueError, "selected release"):
            genesis.prepare_genesis(self.out, self.bins, "f" * 40, self.workspace, self.manifest)
        (self.out / "operator.key").write_text("existing")
        with self.assertRaisesRegex(ValueError, "new runtime directory"):
            self.prepare()
        self.assertEqual((self.out / "operator.key").read_text(), "existing")
        self.assertFalse((self.out / "commands").exists())

    def test_stale_genesis_does_not_bind_validator_clients(self):
        (self.out / "stale").touch()
        with self.assertRaisesRegex(ValueError, "did not change"):
            self.prepare()
        self.assertFalse((self.out / "clients").exists())

    def test_generated_network_id_requires_checked_hash(self):
        path = self.out / "genesis.expected_hash"
        path.write_text("hash:" + "3" * 64 + "#AAAA\n")
        path.chmod(0o600)
        with self.assertRaisesRegex(ValueError, "checksum"):
            genesis._network_id(self.out)

    def test_public_bundle_must_match_native_genesis(self):
        (self.out / "wrong-hash").touch()
        with self.assertRaisesRegex(ValueError, "seated genesis"):
            self.prepare()
        self.assertFalse((self.out / "clients").exists())

    def test_duplicate_placement_stops_before_staging(self):
        (self.out / "duplicate").touch()
        with self.assertRaisesRegex(ValueError, "distinct generated"):
            self.prepare()
        self.assertFalse((self.out / "inrou-stage").exists())

    def test_inrou_failure_never_downgrades_or_exposes_child_output(self):
        (self.out / "fail-stage").touch()
        with self.assertRaisesRegex(RuntimeError, "inrou-stage failed") as error:
            self.prepare()
        self.assertNotIn("private-staging-detail", str(error.exception))
        log = self.out / "inrou-stage.log"
        self.assertIn("private-staging-detail", log.read_text())
        self.assertEqual(stat.S_IMODE(log.stat().st_mode), 0o600)
        self.assertFalse((self.out / "units-initial").exists())


if __name__ == "__main__":
    unittest.main()
