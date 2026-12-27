"""Compare the regular Makoto operator command with an independently exported Rust profile."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile


def tail_bounds(profile):
    if profile[:4] != b"MKP1":
        raise ValueError("unexpected profile format")
    at = 4 + 32 + 48 + 48 + 2
    fields = []
    for _ in range(3):
        width = int.from_bytes(profile[at:at + 2], "big")
        start = at + 2
        at = start + width
        if width == 0 or at > len(profile):
            raise ValueError("invalid profile field")
        fields.append((start, at))
    return fields[1]


def check(binary, config, genesis, inputs, policy_reference=None, paired_reference=None):
    stock = (inputs / "stock.profile").read_bytes()
    expected = (inputs / "rust-observer.profile").read_bytes()
    remote = (inputs / "source.bls.hex").read_text().strip()
    pin = (inputs / "original.sha256").read_text().strip()
    policy = inputs / "policies.json"
    selection = json.loads(policy.read_bytes())
    assert hashlib.sha256(genesis.read_bytes()).hexdigest() == pin
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)

        def run(name, *, sha=pin, key=remote, release=policy, source=config, repeat=False, expect=0, diagnostic=""):
            out = root / name
            out.mkdir(exist_ok=repeat)
            result = subprocess.run(
                [binary, "peer-profile", source, genesis, sha, key, release, out],
                cwd=root, env={**os.environ, "PATH": ""}, stdin=subprocess.DEVNULL,
                capture_output=True, timeout=120,
            )
            assert result.returncode == expect, (name, result.returncode, expect)
            assert result.stdout == ((diagnostic + "\n").encode() if diagnostic else b""), (name, result.stdout)
            if expect and not repeat:
                assert not list(out.iterdir()), name
            return out / "peer.profile"

        profile = run("normal")
        actual = profile.read_bytes()
        assert actual == expected
        a, b = tail_bounds(actual)
        c, d = tail_bounds(stock)
        assert actual[:a - 2] == stock[:c - 2] and actual[b:] == stock[d:]
        run("normal", repeat=True, expect=1)
        assert profile.read_bytes() == expected
        wrong_pin = bytes([int(pin[:2], 16) ^ 1]).hex() + pin[2:]
        run("foreign-genesis", sha=wrong_pin, expect=3)
        run("invalid-key", key="z" * 96, expect=64)
        run("untrusted-key", key="00" * 48, expect=1)
        negatives = {
            "missing-policy": {k: v for k, v in selection.items() if k != "rules_version"},
            "wrong-type": {**selection, "sm_enabled": 1},
            "short-digest": {**selection, "confidential_policy": "aa"},
            "oversized-version": {**selection, "rules_version": 2**32},
            "repeated-id": {**selection, "host_profiles": ["aa" * 32] * 2},
            "too-many-ids": {**selection, "host_profiles": [f"{i:064x}" for i in range(9)]},
        }
        for name, doc in negatives.items():
            path = root / f"{name}.json"
            path.write_text(json.dumps(doc))
            run(name, release=path, expect=64)
        text = json.dumps(selection)
        for name, document in (
            ("repeated-field", '{"rules_version":1,' + text[1:]),
            ("trailing-input", text + " {}"),
        ):
            path = root / f"{name}.json"
            path.write_text(document)
            run(name, release=path, expect=64)
        alternate = root / "alternate.json"
        policy_hash = selection["nexus_policy"]
        alternate.write_text(json.dumps({
            **selection, "nexus_policy": f"{int(policy_hash[:2], 16) ^ 1:02x}" + policy_hash[2:],
        }))
        run("alternate", release=alternate, expect=3)
        for field in ("confidential_policy", "rules_version"):
            value = selection[field]
            changed = value + 1 if isinstance(value, int) else f"{int(value[:2], 16) ^ 1:02x}" + value[2:]
            alternate.write_text(json.dumps({**selection, field: changed}))
            run("wrong-" + field, release=alternate, expect=3)
        # A remote-only capability remains independently selectable by the operator.
        alternate.write_text(json.dumps({**selection, "sm_enabled": not selection["sm_enabled"]}))
        changed = run("different-remote-crypto", release=alternate).read_bytes()
        assert len(changed) == len(expected) and changed != expected
        assert changed[a:b] == expected[a:b]
        custom = root / "custom.toml"
        def configured_profile(label, settings):
            custom.write_text(f"extends={json.dumps(str(config))}\n{settings}\n")
            run(f"different-{label}-policy", source=custom, expect=3)
            if policy_reference is not None:
                policies = root / f"{label}-inputs"
                policies.mkdir()
                subprocess.run([policy_reference, custom, genesis, policies], check=True, timeout=180)
                digest = (policies / "policy.digest").read_bytes().hex()
                assert digest != policy_hash
                alternate.write_text(json.dumps({**selection, "nexus_policy": digest}))
                configured = run(f"configured-{label}", source=custom, release=alternate).read_bytes()
                if paired_reference is not None:
                    rust_profile = root / f"paired-{label}.profile"
                    transport_key = root / "transport.key"
                    try:
                        subprocess.run([paired_reference, custom, genesis, "ea0130" + remote.upper(),
                                        rust_profile, transport_key], check=True, timeout=900)
                    finally:
                        transport_key.unlink(missing_ok=True)
                    assert configured == rust_profile.read_bytes()
                    print(f"Configured {label} profile matched all {len(configured)} Rust bytes ({digest}).")

        configured_profile("axt", "[nexus.axt]\nslot_length_ms=1001\nmax_clock_skew_ms=73\nproof_cache_ttl_slots=7\nreplay_retention_slots=555")
        configured_profile("staking-commit-lease",
                           "[nexus.staking]\npublic_validator_mode='admin_managed'\nmax_validators=31\n"
                           "[nexus.commit]\nwindow_slots=3\n[nexus.hf_shared_leases]\ndrain_grace_ms=5100")
        configured_profile("sparse-catalog", "[nexus]\nlane_count=5\n[[nexus.lane_catalog]]\nindex=0\nalias='default'\n"
                           "[[nexus.lane_catalog]]\nindex=4\nalias='settlement'\nshard_id=9")
        overlay = root / "policy-scope.toml"
        def inherited(table, setting):
            overlay.write_text(f"extends={json.dumps(str(config))}\n[{table}]\n{setting}\n")
        inherited("nexus.registry", "poll_interval_ms=3000")
        assert run("local-registry-timer", source=overlay).read_bytes() == expected
        unsupported = {
            "routing_policy": "default_lane=0",
            "governance": "modules={}",
            "fusion": "floor_teu=3800",
            "autoscale": "cooldown_blocks=28",
            "da": "ingest_quota_window_blocks=101",
            "endorsement": "quorum=0",
        }
        for group, setting in unsupported.items():
            table = f"nexus.{group}"
            inherited(table, setting)
            run(f"unsupported-{group}", source=overlay, expect=3,
                diagnostic=f"SORA Nexus policy projection does not yet support configured {table}")
        for label, table, setting, reason in (
            ("bad-staking", "nexus.staking", "max_validators=129", "invalid or unsupported SORA Nexus staking setting"),
            ("bad-commit", "nexus.commit", "window_slots=0", "invalid or unsupported SORA Nexus commit window"),
            ("bad-lease", "nexus.hf_shared_leases", "drain_grace_ms=-1", "invalid or unsupported SORA Nexus shared lease setting"),
            ("external-manifests", "nexus.registry", 'manifest_directory="external"',
             "SORA Nexus policy requires the configured lane-manifest sources"),
            ("catalogs", "nexus", "lane_count=0",
             "SORA Nexus policy requires the configured lane and data space catalogs"),
            ("compliance", "nexus.compliance", "enabled=true",
             "SORA Nexus policy requires the configured compliance policy set"),
            ("crypto-selection", "crypto.curves", "allowed_curve_ids=[1]",
             "SORA Nexus policy requires the alternate genesis crypto selection"),
        ):
            inherited(table, setting)
            run(label, source=overlay, expect=3, diagnostic=reason)
    print(f"Matched all {len(expected)} bytes of the independent Rust observer profile ({hashlib.sha256(expected).hexdigest()}).")
    print("The remote identity tail and connection parameters matched the stock validator profile.")
    print("Checked publication, genesis binding, source identity and release policy controls.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("binary", "config", "genesis", "inputs"):
        parser.add_argument(name, type=lambda arg: Path(arg).resolve())
    parser.add_argument("--policy-reference", type=lambda p: Path(p).resolve())
    parser.add_argument("--paired-reference", type=lambda p: Path(p).resolve())
    args = parser.parse_args()
    if args.paired_reference and not args.policy_reference:
        parser.error("--paired-reference requires --policy-reference")
    check(args.binary, args.config, args.genesis, args.inputs, args.policy_reference, args.paired_reference)
