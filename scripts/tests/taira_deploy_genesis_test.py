#!/usr/bin/env python3
"""Exercise fresh Taira assembly using isolated executable fixtures, with no live node."""
import json
import os
from pathlib import Path
import stat
import sys
import tempfile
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
assert os.umask(0o077) == 0o077
assert "--seed" not in args and "--seed-hex" not in args
alternate = Path("alternate-ports").exists()
base, p2p = (28880, 21337) if alternate else (8080, 1337)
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
    assert arg("--profile") == "nexus" and arg("--peers") == "4"
    assert arg("--bind-host") == arg("--public-host") == "127.0.0.1"
    assert int(arg("--base-api-port")) == base and int(arg("--base-p2p-port")) == p2p
    touch(network / "genesis.expected_hash", identity("1") + "\n")
    touch(network / "runtime/onboarding.token", "private-token")
    for i in range(4):
        touch(network / f"peer{i}.toml", f"private-peer-{i}")
elif "seat-parliament" in args:
    assert arg("--config") == str(path("--localnet-dir") / "client.toml")
    operator = Path("bridge-operator")
    assert ("--sccp-operator-public-key" in args) == operator.exists()
    if operator.exists():
        assert arg("--sccp-operator-public-key") == operator.read_text()
    governor = Path("fhe-governor")
    assert ("--fhe-governor-public-key" in args) == governor.exists()
    if governor.exists():
        assert arg("--fhe-governor-public-key") == governor.read_text()
    touch(Path("seated"))
elif args[:2] == ["genesis", "sign"]:
    assert Path("seated").exists()
    assert arg("--replace-expected-hash") == identity("1")
    assert "--fresh-sccp-reset-nonce" in args
    assert path("--sccp-reset-history") == Path.cwd() / "sccp-reset-history"
    assert path("--bound-manifest-out") == Path(args[2])
    for flag in ("--out-file", "--bound-manifest-out", "--nexus-context-output"):
        touch(path(flag))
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
    assert os.read(int(arg("--config-fd")), 128) == f"private-peer-{index}".encode()
    assert arg("--network-id") == identity("3")
    assert arg("--torii-bind-address") == f"127.0.0.1:{base + index}"
    assert arg("--operator-public-key") == "public-operator"
    assert arg("--genesis-file") == f"/srv/taira/taira-validator-{index+1}/releases/{'a'*40}/genesis/genesis.json"
    touch(path("--output"))
elif "inrou-stage" in args:
    assert arg("--mode") == "deploy" and "--json" in args
    expected = "public-clients" if alternate else "clients"
    assert path("--config") == Path.cwd() / expected / "runtime-client.toml"
    assert path("--config").read_text() == "private-client-https://reset.sorafs.taira.sora.org/"
    assert [args[i+1] for i, a in enumerate(args) if a == "--placement-target"] == [
        f"validator{i},peer{i}" for i in range(1,5)]
    assert sorted(p.name for p in path("--bind-validator-config-dir").iterdir()) == [
        f"peer{i}.toml" for i in range(4)]
    if Path("fail-stage").exists():
        sys.exit("private-staging-detail")
    touch(path("--stage-dir") / "receipt.json")
elif "prepare-beacon-inputs" in args:
    assert path("--intent").is_file() and path("--public-inputs").is_dir()
    touch(path("--output"))
elif "prepare-validator-units" in args:
    assert path("--source-manifest") == Path.cwd() / "source-manifest.json"
    assert path("--network-dir") == Path.cwd() / "network"
    assert path("--import-root") == Path(sys.argv[0]).parents[2]
    if "--beacon-inputs" in args:
        assert path("--beacon-inputs").is_file() and path("--output-dir").name == "units-beacon"
    else:
        assert path("--output-dir").name == "units-initial"
    for i in range(1,5):
        touch(path("--output-dir") / f"iroha3d-taira-validator-{i}.service", mode=0o644)
else:
    sys.exit("unrecognized command")
'''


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
        for name in ("kagami", "iroha"):
            tool = self.bins / name
            tool.write_text(f"#!{sys.executable}\nidentities = {ids!r}\n{NATIVE}")
            tool.chmod(0o755)
        self.enterContext(patch.multiple(genesis, RUNTIME_ROOT=runtime, INROU_CANARY=self.workspace,
                                         INROU_ASSETS=self.assets))

    def prepare(self, **options):
        return genesis.prepare_genesis(self.out, self.bins, self.commit, self.workspace, self.manifest,
                                       **options)

    def test_signed_native_flow_and_beacon_handoff(self):
        bundle = self.prepare()
        self.assertEqual(bundle["qualification_scope"], "full_inrou")
        self.assertEqual(len(bundle["validator_clients"]), 4)
        self.assertEqual(len(bundle["validator_configs"]), 4)
        self.assertEqual(Path(bundle["onboarding_token"]).read_text(), "private-token")
        self.assertNotIn("private-token", json.dumps(bundle))
        self.assertNotIn("private-operator", json.dumps(bundle))
        intent = self.out / "topology-intent.json"
        intent.write_text("{}")
        intent.chmod(0o600)
        beacon = genesis.prepare_beacon(self.out, self.bins, intent)
        for units in (bundle["initial_units"], beacon["beacon_units"]):
            self.assertEqual([Path(unit).name for unit in units],
                             [f"iroha3d-{role}.service" for role in constants.SLUGS])
            self.assertTrue(all(stat.S_IMODE(Path(unit).stat().st_mode) == 0o644 for unit in units))
        self.assertEqual(Path(beacon["beacon_inputs"]), self.out / "beacon-inputs.json")
        calls = [json.loads(line) for line in (self.out / "commands").read_text().splitlines()]
        self.assertFalse(any("client-config-rebase" in call for call in calls))
        self.assertFalse((self.out / "public-clients").exists())
        self.assertEqual(calls[0][:2], ["taira", "inrou-workspace"])
        self.assertEqual(calls[1][calls[1].index("--chain-id") + 1], constants.CHAIN_ID)
        with self.assertRaisesRegex(ValueError, "new runtime directory"):
            self.prepare()

    def test_bridge_operator_is_seated_only_when_selected(self):
        key = "ed0120" + "A" * 64
        (self.out / "bridge-operator").write_text(key)
        self.assertEqual(self.prepare(sccp_operator=key)["qualification_scope"], "full_inrou")

    def test_fhe_governor_is_seated_beside_the_bridge_operator(self):
        operator, governor = "ed0120" + "A" * 64, "ed0120" + "B" * 64
        (self.out / "bridge-operator").write_text(operator)
        (self.out / "fhe-governor").write_text(governor)
        self.assertEqual(self.prepare(sccp_operator=operator, fhe_governor=governor)["qualification_scope"],
                         "full_inrou")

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
        for port in (0, True, 65533, 1334, 8081, 8085, 21337):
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
