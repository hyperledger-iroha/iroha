#!/usr/bin/env python3
"""Audit pinned TON inputs using the local native consensus primitives.

Requires Python 3.11+, trusted current Iroha sources, a complete matching
debug dependency graph and rustc, and the original local Taira proof archive.
See README.md. No network, wallet, secrets or environment overrides. Builds
a private disposable executable. Reads only the fixed archive and returns
aggregate observations. This is never a source of live admission decisions.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
SOURCE = HERE.parents[1] / "crates/iroha_sccp/src"
CHECK = runpy.run_path(str(HERE / "check.py"))
require = CHECK["require"]
REQUIRED = {"iroha_allocation", "iroha_model_base", "tiny_keccak", "sha2", "norito",
            "blstrs", "group", "iroha_crypto", "iroha_data_model", "iroha_sumeragi"}
TIP_PROOF = "8a4404e63b318d4c89265775508e001ccee269280e185f79cf9ba4e5f0c9c541"
TIP_HEADER = "db774d4162180e1b51618908f5d32f60b82f67458d8467ea323d6b89a7696a0f"
TIP_STREAM = "2b4233c560403a6fba5e5c388837e1675c6ed0ff3a7d5e2855f528ed0920df26"
TIP_CLIENT = "429663af8500ba4ad1427e18ca126c3258b1addc42737941bcc7947f1a74e5df"
CAPABILITIES = "a612e22f7d26abfa9c1590727b8f512f3bae0b1e6a5193412baa361c9f07d611"
DETAIL = "023dc038f2c97fea78a27a32c31f582435b6d3376cf19b77707c051ef7035ab5"
SNAPSHOT_RECEIPT = "81f35745e5396ed896a9a8398d1fbffa86da07d532b1400ab1fba8a5b4fe9236"
SNAPSHOT_POLICY = "0c55e052733d028f5452a1f5c1ece4a74ed9db76051d7f2a9a91033f3dcf4fb7"
PROFILES = ("ethereum_mainnet", "bsc_mainnet", "ton_mainnet", "ton_testnet")
PROOFS = (None, TIP_PROOF, "424fd15906373fff18f0007be658e1d5100faae723971e18249352dc3c1b65d7",
          "08dea33edd0476cdd8a1533255c236c8e3af43c351cfc3488dc2763b1b690922",
          "689089dee6ed72df9450e699870227abf59c1f6ce229cfca0d50ef6cb5701a1c")
HEADERS = (CHECK["FINAL_HEADER"], TIP_HEADER, "9ddd2a77461a0f26205835c0766059191e63d364bc2518ab151addc36c78b36d",
           "01df02d01368788884909ba5047c98d946c870e8984024640de6d57a9a28652b",
           "00a7e0718e9e806779310d3d4457d75b3b384ccd307df29246102b67804fc5bb")
STREAMS = (CHECK["STREAM"], TIP_STREAM, "ff9aa83b7d98b0f2befac9dc5140bca8d502b2e4b4f6d2f0e29bcd9c7cce177b",
           "4f0538343636d1ccb4d891590aa7723192a2463a836ff917b359503e69000e07",
           "7bd986e77fd1bd313ad2c626ca5b78a1d96d796cf9c21adb1f5cac7e99b611f2")
CLIENTS = (CHECK["EXPECTED"]["computed_client_sha256_at_22412"], TIP_CLIENT,
           "7b193ae8cdeaffe5820dc9decd3772b4bf758771ab717c4d33394943902f68c3",
           "4afbad7ab8e5335049ed429fb573e28b37986d6bcdfe1e2a46ea4c7769406f74",
           "e30e3230c5e889d03e3ed306c8e20d9ded918e99dbff1bda6a06e3059a60fe4d")
WITNESS = "2c03a0aa0c457e30e3553ab89b3ed1c3136bc15a6623b3b8f505a30c5969ac18"
CAPTURES = {
    22413: ("", CAPABILITIES, DETAIL),
    22414: ("-22414", "6ffab1f8949f9b871663e120c9f8a86df62cfdfc28e13f0b9710f047e1c434c0",
            "059bb0ae377e185f8a206448195a61fd817646a604a684e7923ff16f0a7db8a2"),
    22415: ("-22415", "4b85144839ac919b41de7fe82d6e338b64b4edd291231f2ea073fd2ab045337d",
            "92bfa42d51f4eb0b798d447ec5e51a3280ec2355ac2e508bbcf95796e3a8fdb5"),
    22416: ("-22416", "807c6034ecb32278de3474b3b8c834b2300779ac764bb8a6071bcb7b853639f9",
            "f06105c2ce4f1097d8233e8cd21d6df1dae58c51190b425ad8741eb2c4526f5e"),
}


def pinned(path, digest):
    require(path.is_file() and not path.is_symlink())
    with path.open("rb") as stream:
        data = stream.read(81921)
    require(len(data) <= 81920 and hashlib.sha256(data).hexdigest() == digest)
    return data


def extend(base, successor, index=1):
    require(1 <= index < len(PROOFS))
    proof = pinned(successor, PROOFS[index])
    height = 22412 + index
    parent = bytes.fromhex(HEADERS[index - 1])
    require(CHECK["header_id"](proof, height, parent).hex() == HEADERS[index])
    record, = CHECK["entries"](height, proof)
    data = base + record
    require(hashlib.sha256(data).hexdigest() == STREAMS[index])
    return data


def core_policy(selection):
    """Core state.rs sccp_policy_hash_of_active_profiles and zk_policy_put_bytes."""
    raw = bytes.fromhex(selection)
    require(len(raw) == 32)
    digest = hashlib.sha256()
    for value in (b"iroha:sccp:policy:v1", raw):
        digest.update(len(value).to_bytes(8, "big"))
        digest.update(value)
    return digest.hexdigest()


def snapshot_observation(path, report):
    # The independent snapshot tool checks the manifest signatures. Only
    # compare the output receipt with the historical source here.
    observed = json.loads(pinned(path, SNAPSHOT_RECEIPT))
    policy = core_policy(report["historical_genesis_selection_hash"])
    require(observed["height"] == report["height"] == 22413)
    require(observed["block_hex"] == TIP_HEADER)
    require(observed["sccp_policy_hash"] == policy == SNAPSHOT_POLICY)
    return {
        "receipt_sha256": SNAPSHOT_RECEIPT,
        "manifest_sha256": observed["manifest_sha256"],
        "historical_genesis_policy_matched": True,
        "reported_sccp_policy_hash": observed["sccp_policy_hash"],
        "signatures_reverified_here": False,
        "snapshot_payload_verified_here": False,
    }


def compare_public(directory, report):
    """Compare stored state with the public API and label observations separately."""
    suffix, capabilities, detail = CAPTURES[report["height"]]
    if isinstance(directory, list):
        directory, = [d for d in directory if (d / f"ton-testnet{suffix}.json").exists()]
    data = json.loads(pinned(directory / f"ton-testnet{suffix}.json", detail))
    caps = json.loads(pinned(directory / f"capabilities{suffix}.json", capabilities))
    require(caps["committed_height"] == report["height"])
    require(caps["network_id"].lower() == "4978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d91")
    require(data["light_client"] == report["light_client"])
    require(data["light_client"]["params"]["ws_bound_ms"] == 0)
    require(data["sets"] == {"count": report["distinct_epochs"], "oldest_set_id": 103522129,
                             "latest_set_id": report["light_client"]["head"]["latest_set_id"]})
    require(data["checkpoints"]["count"] == 0)
    profiles = caps["light_client_profiles"]
    require([p["network"]["network"] for p in profiles] == list(PROFILES))
    require([p["version"] for p in profiles] == [1, 1, 1, 2])
    require([p["profile_hash"].lower() for p in profiles] == report["compared_profiles"])
    require(caps["profiles_policy_hash"].lower() == report["active_profiles_policy_hash"])
    require(profiles[-1]["profile_hash"].lower() == report["recorded_profile_hash"])
    require(profiles[-1]["activation_height"] == 18072)
    require(profiles[-1]["proposal_id"].lower() == "1aa11c0a5a55fb03845e3c64f5eae3f2cbc31ec85e7699d6afa03a60cc96e9d4")
    require(profiles[-1]["supported_until_ms"] == data["supported_until_ms"] == 1814313600001)
    require(data["usable"] is True)
    observed = data["weak_subjectivity_deadline_ms"]
    difference = observed - report["latest_v1_deadline_ms"]
    require(difference == 604800000)
    return {
        "light_client_matched": True,
        "capabilities_sha256": capabilities,
        "detail_sha256": detail,
        "reported_usable": data["usable"],
        "reported_ws_bound_ms": data["light_client"]["params"]["ws_bound_ms"],
        "reported_exclusive_support_horizon_ms": data["supported_until_ms"],
        "reported_deadline_ms": observed,
        "observed_deadline_minus_v1_ms": difference,
        "reported_profiles_policy_hash": caps["profiles_policy_hash"].lower(),
        "recomputed_profiles_policy_hash": report["active_profiles_policy_hash"],
        "active_core_policy_hash": core_policy(report["active_profiles_policy_hash"]),
        "reported_ton_mainnet_v1_hash": profiles[2]["profile_hash"].lower(),
        "other_v1_profile_differences": [PROFILES[i] for i in report["differing_other_v1_profiles"]],
    }


def timing_group(count, worst, offset):
    """A bound over one fixed history, never a clock or an admission input."""
    require(type(worst) is int and 0 <= worst < offset)
    return {"samples": count, "max_ms_past_v1": worst,
            "minimum_ms_before_derived_deadline": offset - worst}


def timing_comparison(directory, native):
    """Compare the observed offset with maximum lag at every signed hop and epoch opening."""
    cuts = native["timing_cuts"]
    require(len(cuts) in (3, 4))
    require([c["height"] for c in cuts] == list(range(22413, 22413 + len(cuts))))
    require(cuts[-1]["height"] == native["height"])
    rows = []
    for cut in cuts:
        observed = compare_public(directory, {**native, **cut})
        rows.append({"height": cut["height"], "stake_unlock_ms": cut["latest_stake_unlock_ms"],
                     "v1_deadline_ms": cut["latest_v1_deadline_ms"],
                     "observed_deadline_ms": observed["reported_deadline_ms"],
                     "offset_ms": observed["observed_deadline_minus_v1_ms"],
                     "detail_sha256": observed["detail_sha256"],
                     "capabilities_sha256": observed["capabilities_sha256"]})
    unlocks = [row["stake_unlock_ms"] for row in rows]
    require(unlocks[0] == unlocks[1])
    require(all(b - a == 3600000 for a, b in zip(unlocks[1:], unlocks[2:])))
    require(all(row["stake_unlock_ms"] - row["v1_deadline_ms"] == 3600000 for row in rows))
    offset = rows[0]["offset_ms"]
    require(all(row["offset_ms"] == offset for row in rows))
    return {
        "observations_only": True, "profile_formula_authenticated": False,
        "admission_authority": False, "distinct_unlocks": len(set(unlocks)), "offset_ms": offset,
        "observations": rows,
        "accepted_signers": timing_group(native["accepted_hops"],
                                         native["max_accepted_signer_lag_ms"], offset),
        "duplicate_signers": timing_group(native["rejected_repeated_hops"],
                                          native["max_duplicate_signer_lag_ms"], offset),
        "epochs_including_bootstrap": timing_group(native["distinct_epochs"],
                                                  native["max_new_epoch_lag_ms"], offset),
    }


def checked_audit(audit, keyed):
    """Accept only this exact historical aggregate, with or without the four witnesses."""
    expected = ("a572dd0b29364fe0976793a569cccd53b6cee01deee38fc206c0c89f4c58083f" if keyed else
                "78e7321dd47a7ec8dfacb6833df266120fbf281f112ef87ae8f470d3dd9833be")
    raw = json.dumps(audit, sort_keys=True, separators=(",", ":")).encode()
    require(hashlib.sha256(raw).hexdigest() == expected)
    require(audit["witness_sha256"] == (WITNESS if keyed else None))
    # Raw selectors are useful for the independent request. The public
    # summary only needs the set ids and row commitments.
    result = {k: v for k, v in audit.items() if k not in ("client_key_hex", "sample_rows")}
    result["sample_rows"] = [{k: v for k, v in row.items() if k != "key_hex"}
                             for row in audit["sample_rows"]]
    result["confirmed_guard_refusal_heights"] = [21674, 21764]
    result["all_set_witnesses_verified"] = False
    return result


def receipt(native, successors, public_dir=None, snapshot=None, keyed=False):
    """Bound the native output to aggregate facts and preserve the V1 refusal."""
    require(0 <= successors < len(PROOFS) and (not keyed or successors == 4))
    hops = (439, 441, 442, 443, 445)[successors]
    wanted = {
        "height": 22412 + successors,
        "computed_client_sha256": CLIENTS[successors],
        "v1_bootstrap_stale_from_ms": 1796957955000,
        "bootstrap_ms_after_lock": 2986177,
        "v1_stale_advance_inputs": 277 + successors,
        "accepted_advances": 275 + successors,
        "rejected_stale_guard_duplicates": 2,
        "accepted_hops": hops,
        "rejected_repeated_hops": 12,
        "accepted_hop_signatures": (4462, 4482, 4492, 4502, 4522)[successors],
        "repeated_hop_signatures": 120,
        "accepted_hops_after_lock": 26,
        "max_accepted_hop_ms_after_lock": 12642737,
        "accepted_hops_stale_v1": hops,
        "distinct_epochs": hops + 1,
        "inbound_verified": True,
        "negative_controls": 4,
    }
    require(all(type(native[k]) is type(v) and native[k] == v for k, v in wanted.items()))
    historical = native["historical_genesis_selection_hash"]
    compiled = native["local_genesis_selection_hash"]
    require(core_policy(historical) == SNAPSHOT_POLICY)
    public = compare_public(public_dir, native) if public_dir is not None else None
    observed = snapshot_observation(snapshot, native) if snapshot is not None else None
    client = native["light_client"]
    if successors >= 3 and public_dir is not None:
        wanted["historical_timing_comparison"] = timing_comparison(public_dir, native)
    if successors == 4:
        wanted["native_audit"] = checked_audit(native["audit"], keyed)
    return dict(wanted, state_hash=client["state_hash"].lower(),
                latest_stake_unlock_ms=native["latest_stake_unlock_ms"],
                latest_v1_deadline_ms=native["latest_v1_deadline_ms"],
                epoch_duration_seconds=3600, stake_held_for_seconds=1800,
                local_ton_mainnet_v1_hash=native["local_ton_mainnet_v1_hash"],
                local_genesis_selection_hash=compiled, local_genesis_core_policy_hash=core_policy(compiled),
                historical_genesis_selection_hash=historical, historical_genesis_core_policy_hash=core_policy(historical),
                historical_ton_mainnet_v1_hash=native["compared_profiles"][2],
                recorded_ton_testnet_v2_hash=native["recorded_profile_hash"],
                local_catalog_matches_v2=native["local_catalog_matches_v2"],
                public_observations=public, snapshot_observation=observed,
                input_stream_sha256=STREAMS[successors],
                base_window_sha256=CHECK["WINDOW"], successor_sha256=PROOFS[successors],
                last_header=HEADERS[successors],
                v1_chain_admitted=False, v2_validator_rules_verified=False,
                taira_certificates_reverified=False, live_authority=False)


def dependencies(debug, sccp_build=None):
    """Match direct dependencies to one existing production SCCP build."""
    fingerprint = debug / ".fingerprint"
    deps = debug / "deps"
    candidates = [p for p in fingerprint.glob("iroha_sccp-*/lib-iroha_sccp.json")
                  if (sccp_build is None or p.parent.name == f"iroha_sccp-{sccp_build}")
                  and (deps / f"lib{p.parent.name}.rlib").is_file()
                  and json.loads(p.read_bytes())["features"] == "[]"]
    if len(candidates) != 1:
        raise ValueError("Select one existing native dependency graph with --sccp-build")
    metadata, = candidates
    result = {}
    for _, name, _, identifier in json.loads(metadata.read_bytes())["deps"]:
        if name not in REQUIRED:
            raise ValueError("Unexpected dependency")
        digest = identifier.to_bytes(8, "little").hex()
        record, = [f for f in fingerprint.glob(f"*/lib-{name}") if f.read_text() == digest]
        result[name] = deps / f"lib{name}-{record.parent.name.rsplit('-', 1)[1]}.rlib"
    if set(result) != REQUIRED:
        raise ValueError("Incomplete graph")
    result["hex"], = deps.glob("libhex-*.rlib")
    if not all(p.is_file() and not p.is_symlink() for p in result.values()):
        raise ValueError("Missing native library")
    return result


def build(work, compiler, debug, sccp_build=None):
    # Use the exact crate source, including its private native primitives.
    # Append a private executable entry point and a read-only observer.
    # Do not export a library or rewrite signature, clock or profile code.
    for path in SOURCE.iterdir():
        if path.name == "ton_native.rs":
            inspector = json.dumps(str(HERE / "disclosures.rs"), ensure_ascii=False)
            (work / path.name).write_bytes(path.read_bytes() + f"""
#[path = {inspector}]
pub(crate) mod disclosures;
""".encode())
        elif path.name != "lib.rs":
            (work / path.name).symlink_to(path)
    main = json.dumps(str(HERE / "main.rs"), ensure_ascii=False)
    entry = (SOURCE / "lib.rs").read_bytes() + f"""
extern crate self as iroha_sccp;
#[allow(dead_code)]
#[path = {main}]
mod suffix;
fn main() {{ suffix::rules::main() }}
""".encode()
    (work / "archive.rs").write_bytes(entry)
    command = [str(compiler), "--edition=2024", "--crate-name", "iroha_sccp",
               "--cfg", "ton_archive_rules", "-C", "debuginfo=0",
               "-L", f"dependency={debug / 'deps'}", "archive.rs", "-o", "audit"]
    for name, path in sorted(dependencies(debug, sccp_build).items()):
        command.extend(["--extern", f"{name}={path}"])
    for folder in sorted({p.parent for p in debug.glob("build/*/out/*.a")}):
        command.extend(["-L", f"native={folder}"])
    subprocess.run(command, cwd=work, timeout=1200, check=True,
                   env=dict(os.environ, TMPDIR=str(work)))
    return work / "audit"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, action="append", required=True,
                        help="Directory of original HEIGHT.norito proofs. Repeat for split archives.")
    parser.add_argument("--rustc", type=Path, required=True, help="Matching trusted rustc executable")
    parser.add_argument("--debug", type=Path, required=True, help="Trusted prebuilt debug directory")
    parser.add_argument("--sccp-build", help="Cargo artifact suffix of the SCCP dependency graph when multiple builds exist")
    parser.add_argument("--successor", type=Path, action="append", default=[],
                        help="Check 22413.norito. Repeat in order through 22416.")
    parser.add_argument("--public-dir", type=Path, action="append",
                        help="Compare pinned observations. Repeat for split capture directories.")
    parser.add_argument("--witness", type=Path,
                        help="Verify the pinned 22416 client and three retained consensus sets")
    parser.add_argument("--snapshot-receipt", type=Path,
                        help="Compare the independent pinned 22413 snapshot observation")
    args = parser.parse_args()
    if len(args.successor) >= len(PROOFS) or (args.public_dir and not args.successor):
        parser.error("Pass --successor one to four times to compare observations")
    if args.witness and len(args.successor) != 4:
        parser.error("--witness requires the 22416 target")
    if args.snapshot_receipt and len(args.successor) != 1:
        parser.error("--snapshot-receipt requires the 22413 target")
    os.umask(0o077)
    try:
        data = CHECK["pack"](args.archive)
        for index, path in enumerate(args.successor, 1):
            data = extend(data, path, index)
        if args.witness:
            data += pinned(args.witness, WITNESS)
        with tempfile.TemporaryDirectory(prefix="taira-ton-") as temp:
            native = build(Path(temp), args.rustc.absolute(), args.debug.absolute(), args.sccp_build)
            command = [str(native)] + (["--witness"] if args.witness else [])
            result = subprocess.run(command, input=data, cwd=temp, timeout=600,
                                    capture_output=True, check=True)
            report = receipt(json.loads(result.stdout), len(args.successor),
                             args.public_dir, args.snapshot_receipt, bool(args.witness))
            print(json.dumps(report, sort_keys=True, indent=2))
    except (KeyError, OSError, ValueError, subprocess.SubprocessError):
        parser.exit(1, "TON archive or diagnostic build refused\n")


if __name__ == "__main__":
    main()
