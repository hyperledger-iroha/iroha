"""Inspect authenticated Iroha 3 bundles. Requires Python 3.11+ and zstd.

The release coordinator inventories every target. The separate smoke entrypoint
requires a matching machine. Both run bundled programs on native targets, so
verify the release manifest and artifact digests before checking downloads.
"""

from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from pathlib import Path

# Windows uses native Python. The POSIX runner loads the checked contract
# before reading this file and requires Unix-only descriptor operations.
if sys.platform == "win32":
    if not sys.flags.isolated or not sys.flags.no_site:
        raise SystemExit("Windows bundle checks require python -I -S")
    sys.path.append(str(Path(__file__).resolve().parents[1]))
    try:
        from scripts import release_artifact_contract as contract
    finally:
        sys.path.pop()
else:
    import release_artifact_contract as contract

TARGETS = {
    "x86_64-unknown-linux-gnu": ("linux", "x86_64"),
    "aarch64-unknown-linux-gnu": ("linux", "aarch64"),
    "x86_64-apple-darwin": ("mac", "x86_64"),
    "aarch64-apple-darwin": ("mac", "aarch64"),
    "x86_64-pc-windows-msvc": ("win", "x86_64"),
}
CONFIGS = ["config/client.toml", "config/config.toml"]
PROGRAMS = ("iroha3d", "iroha", "kagami", "koto", "sorafs_governance_dag", "attachment_sanitizer")
PROBES = {"iroha3d": "--version", "iroha": "--help", "kagami": "--help", "koto": "--version"}
# The bundle checker also runs outside the checkout. Its ABI pin is tested
# against the node's compiled release identity in build_release_bundle_test.py.
IVM_ABI_V1 = "53704f53d8ca5eef21077f3f678b89dcd3d248a7ad25eb5e33514743dcd72ca5"
SIGNER = "bin/sorafs_external_software_signer"
BROKER = "libexec/iroha-runtime-provider-broker-v1"


def native_host() -> tuple[str, str]:
    system = {"Linux": "linux", "Darwin": "mac", "Windows": "win"}.get(platform.system(), "")
    machine = platform.machine().lower()
    return system, {"arm64": "aarch64", "amd64": "x86_64"}.get(machine, machine)


def matches_target(path: Path, target: str) -> bool:
    """Check executable format and CPU without invoking a foreign loader."""
    system, arch = TARGETS[target]
    with path.open("rb") as stream:
        header = stream.read(64)
        if len(header) != 64:
            return False
        if system == "linux":
            return contract.linux_gnu_elf_matches_target(header, target)
        if system == "mac":
            cpu = {"x86_64": 0x01000007, "aarch64": 0x0100000C}[arch]
            return (
                header[:4] == b"\xcf\xfa\xed\xfe"  # little-endian MH_MAGIC_64
                and int.from_bytes(header[4:8], "little") == cpu
                and int.from_bytes(header[12:16], "little") == 2  # MH_EXECUTE
            )
        if header[:2] != b"MZ":
            return False
        stream.seek(int.from_bytes(header[60:64], "little"))
        pe = stream.read(26)
        flags = int.from_bytes(pe[22:24], "little")
        return (
            pe[:6] == b"PE\0\0\x64\x86"  # IMAGE_FILE_MACHINE_AMD64
            and flags & 0x2002 == 2  # executable image, no DLL
            and pe[24:26] == b"\x0b\x02"  # PE32+
        )


def unpack(bundle: Path, directory: Path, zstd: str) -> dict[str, int]:
    """Only materialize unique ordinary files under the canonical bundle root."""
    prefix = bundle.name.removesuffix(".tar.zst")
    modes = {}
    with subprocess.Popen(
        [zstd, "--long=31", "-dc", "--", str(bundle)], stdout=subprocess.PIPE
    ) as decoder:
        assert decoder.stdout is not None
        with tarfile.open(fileobj=decoder.stdout, mode="r|") as archive:
            for member in archive:
                root, _, name = contract.canonical_relative_path(member.name).partition("/")
                if root != prefix or not (member.isdir() or member.isfile()):
                    raise ValueError(f"unexpected archive entry {member.name!r}")
                path = directory / name
                if member.isdir():
                    if name:
                        path.mkdir()
                    continue
                with archive.extractfile(member) as source, path.open("xb") as output:
                    shutil.copyfileobj(source, output)
                modes[name] = member.mode
        # Consume tar padding so zstd can finish verifying the compressed stream.
        while decoder.stdout.read(65536):
            pass
        if decoder.wait():
            raise ValueError(f"failed to decompress {bundle}")
    return modes


def describe(path: Path, relative: str) -> dict:
    with path.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    return {"path": relative, "size": path.stat().st_size, "sha256": digest}


def check_koto_probe(lines: list[str], version: str) -> None:
    """Require the native compiler to report the bundle version and Core's ABI."""
    if lines != [
        f"koto {version}",
        f"compiler: kotodama_lang/{version}",
        "target: IVM 1.1 bytecode (.to), ABI v1",
        f"abi_hash: {IVM_ABI_V1}",
    ]:
        raise ValueError("koto --version disagrees with the bundle version, compiler or IVM ABI")


def probe_koto_arguments(compiler: Path) -> dict[str, int]:
    """Compile and execute two callers of the same private function on the native host."""
    # In this declaration order a literal from zero() used to replace the
    # argument supplied to any(). Both compilers report the same version.
    with tempfile.TemporaryDirectory(prefix="koto-arguments-") as temporary:
        root = Path(temporary)
        (root / "chain.ko").write_text("""seiyaku Chain {
    view fn zero() authorize(anyone) -> quantity { return outer(0); }
    fn outer(quantity _ x) -> quantity { return inner(x) + inner(x); }
    fn inner(quantity _ x) -> quantity { return x + 1; }
    view fn any(quantity x) authorize(anyone) -> quantity { return outer(x); }
}
""", encoding="utf-8")
        (root / "chain.test.ko").write_text("""module ChainTest {
    koto_test { target: "chain.ko" }
    fixture world { actor("alice"); caller("alice"); }
    #[test(fixture = "world")]
    fn independent_arguments() {
        test::assert_eq(actual: test::invoke_kotoage(kotoage: "zero", arguments: {}), expected: 2);
        test::assert_eq(actual: test::invoke_kotoage(kotoage: "any", arguments: { x: 40 }), expected: 82);
    }
}
""", encoding="utf-8")
        result = subprocess.run(
            [str(compiler), "test", "chain.test.ko", "--format", "json"],
            cwd=root, capture_output=True, check=True, timeout=30,
        )
    return check_koto_arguments(result.stdout)


def check_koto_arguments(payload: bytes) -> dict[str, int]:
    """Require a single passing test and reconcile the gas charged to each call."""
    try:
        report = contract.load_json_object(payload, "koto test")
        # Reject non-finite values even in the timing fields we do not retain.
        contract.canonical_json_bytes(report)
    except (ValueError, contract.ReleaseArtifactError) as exc:
        raise ValueError(f"koto test returned invalid JSON: {exc}") from exc
    error = "koto test did not demonstrate independent arguments for both callers"
    if (report.get("seiyaku") != "Chain"
            or report.get("target") != "chain.ko"
            or type(report.get("passed")) is not int or report["passed"] != 1
            or type(report.get("failed")) is not int or report["failed"] != 0):
        raise ValueError(error)
    match report.get("tests"):
        case [{"name": "independent_arguments", "file": "chain.test.ko",
               "passed": True, "failure": None, "gas": total,
               "calls": [{"kotoage": "zero", "gas": zero}, {"kotoage": "any", "gas": any_gas}]}]:
            if (all(type(gas) is int and 0 < gas < 2**64 for gas in (zero, any_gas, total))
                    and total == zero + any_gas):
                return {"zero": zero, "any": any_gas}
    raise ValueError(error)


def read_inventory(path: Path) -> tuple[contract.StableFile, dict]:
    """Read one bounded, single-target report without following links."""
    info, payload = contract.stable_read_path(path, max_size=1024 * 1024)
    report = contract.load_json_object(payload, path.name)
    contract.canonical_json_bytes(report)
    match report.get("entries"):
        case [dict() as entry]:
            return info, entry
    raise ValueError(f"expected one inventory entry in {path}")


def native_gas(entry: dict, anchor: dict, version: str) -> dict[str, int]:
    """Bind the native observations to the executable identities in the coordinator inventory."""
    if (entry["native_probes"] != "passed"
            or anchor["native_probes"] not in ("passed", "not_run_foreign_target")):
        raise ValueError(f"missing native execution for {entry['target']}")
    suffix = ".exe" if entry["os"] == "win" else ""
    probes = {f"bin/{name}{suffix}": option for name, option in PROBES.items()}
    gas = None
    for observed, expected in zip(entry["executables"], anchor["executables"], strict=True):
        if (type(observed["size"]) is not int or observed["size"] <= 0
                or any(observed[key] != expected[key] for key in ("name", "path", "size", "sha256"))):
            raise ValueError(f"executable differs from coordinator inventory for {entry['target']}")
        option = probes.pop(observed["path"], None)
        if option is None:
            continue
        name = observed["name"]
        lines = observed["command_output"]
        if (observed["path"] != f"bin/{name}" or observed["command"] != f"{name} {option}"
                or not isinstance(lines, list) or not all(isinstance(line, str) for line in lines)
                or not any(line.strip() for line in lines)):
            raise ValueError(f"missing native {name} probe")
        if name == f"koto{suffix}":
            check_koto_probe(lines, version)
            gas = observed["argument_probe_gas"]
            if (not isinstance(gas, dict) or set(gas) != {"zero", "any"}
                    or any(type(value) is not int or value <= 0 for value in gas.values())
                    or sum(gas.values()) >= 2**64
                    or (anchor["native_probes"] == "passed" and expected["argument_probe_gas"] != gas)):
                raise ValueError(f"invalid or inconsistent native gas for {entry['target']}")
    if probes or gas is None:
        raise ValueError(f"missing native probes: {sorted(probes)}")
    return gas


def compare_native(manifest: Path, verified_digest: str, native_dir: Path) -> dict:
    """Compare operator-authenticated host reports after separate manifest verification."""
    info, payload = contract.stable_read_path(manifest, max_size=contract.MAX_RELEASE_MANIFEST_SIZE)
    if info.sha256 != verified_digest:
        raise ValueError("manifest differs from the verified aggregate")
    release = contract.load_canonical_release_manifest(payload)
    rows = [row for row in release["artifacts"] if row["kind"] in ("bundle", "bundle-inventory")]
    by_path = {row["path"]: row for row in rows}
    if len(rows) != 2 * len(TARGETS):
        raise ValueError("expected exactly five release bundles and five coordinator inventories")
    version = release["version"]
    results = {}
    baseline = None
    for target, (system, arch) in TARGETS.items():
        stem = f"iroha3-{version}-{system}-{arch}"
        name = f"release_bundle_inventory-{system}-{arch}.json"
        archive = by_path[stem + ".tar.zst"]
        receipt = by_path[name]
        anchor_info, anchor = read_inventory(manifest.parent / "artifacts" / name)
        if ((archive["target"], archive["kind"], archive["profile"]) != (target, "bundle", "iroha3")
                or (receipt["target"], receipt["kind"], receipt["profile"]) != (target, "bundle-inventory", "shared")
                or (anchor_info.size, anchor_info.sha256) != (receipt["size"], receipt["sha256"])):
            raise ValueError(f"invalid release commitments for {target}")
        native_info, entry = read_inventory(native_dir / name)
        fields = {"profile": "iroha3", "config": "nexus", "target": target, "os": system,
                  "arch": arch, "profile_dir": stem, "version": version, "commit": release["commit"],
                  "built_at": release["built_at"], "features": anchor["features"],
                  "bundle_size": archive["size"], "bundle_sha256": archive["sha256"]}
        if (type(entry["bundle_size"]) is not int
                or any(entry[key] != value or anchor[key] != value for key, value in fields.items())):
            raise ValueError(f"inventory differs from the release for {target}")
        gas = native_gas(entry, anchor, version)
        if baseline is not None and gas != baseline:
            raise ValueError(f"private-call gas differs on {target}: {gas} vs {baseline}")
        baseline = gas
        results[target] = {"bundle_sha256": archive["sha256"], "inventory_sha256": native_info.sha256,
                           "executables": {row["path"]: row["sha256"] for row in entry["executables"]}}
    return {"scope": "native_inventory_comparison", "manifest_sha256": info.sha256,
            "commit": release["commit"], "version": version, "argument_probe_gas": baseline,
            "targets": results}


def inspect(bundle: Path, directory: Path, *, zstd: str, version: str | None, smoke: bool) -> dict:
    modes = unpack(bundle, directory, zstd)
    with (directory / "PROFILE.toml").open("rb") as stream:
        meta = tomllib.load(stream)
    if meta.get("profile") != "iroha3" or meta.get("config") != "nexus":
        raise ValueError("expected iroha3 profile and nexus configuration")
    if version and meta.get("version") != version:
        raise ValueError(f"expected version {version}, found {meta.get('version')}")
    target = meta.get("target")
    if not isinstance(target, str) or target not in TARGETS:
        raise ValueError(f"unsupported release target {target!r}")
    system, arch = TARGETS[target]
    stem = f"iroha3-{meta['version']}-{system}-{arch}"
    if (meta.get("os"), meta.get("arch")) != (system, arch) or bundle.name != stem + ".tar.zst":
        raise ValueError(f"profile and archive name must match {target}")
    if meta.get("external_software_signer") != ("absent" if system == "win" else "packaged"):
        raise ValueError(f"incorrect external software signer setting for {target}")
    metadata = {
        key: meta[key]
        for key in (
            "profile", "config", "version", "commit", "built_at", "os", "arch", "target", "features"
        )
    }
    native = (system, arch) == native_host()
    if smoke and not native:
        raise ValueError(f"native smoke requires a matching host for {target}")
    if sorted(name for name in modes if name.startswith("config/")) != CONFIGS:
        raise ValueError(f"expected only {', '.join(CONFIGS)} in config/")
    suffix = ".exe" if system == "win" else ""
    binaries = [f"bin/{program}{suffix}" for program in PROGRAMS]
    if system != "win":
        binaries.extend((SIGNER, BROKER))
    actual = {name for name in modes if name.startswith(("bin/", "libexec/"))}
    if actual != set(binaries):
        raise ValueError(f"unexpected binary inventory: {sorted(actual ^ set(binaries))}")
    executables = {}
    for name in binaries:
        path = directory / name
        if modes[name] != 0o755 or not matches_target(path, target):
            raise ValueError(f"{name} is not an executable for {target}")
        executables[name] = {"name": path.name, **describe(path, name)}
    if system != "win" and executables[SIGNER]["sha256"] != executables[BROKER]["sha256"]:
        raise ValueError("runtime provider broker differs from external software signer")

    # Validate the whole bundle before executing even a native command.
    if native:
        for info in executables.values():
            path = directory / info["path"]
            if option := PROBES.get(path.stem):
                path.chmod(0o755)
                process = subprocess.run(
                    [str(path), option], text=True, capture_output=True, check=True, timeout=15
                )
                info["command"] = f"{path.name} {option}"
                if path.stem == "koto":
                    lines = process.stdout.splitlines()
                    check_koto_probe(lines, meta["version"])
                    info["command_output"] = lines
                    info["argument_probe_gas"] = probe_koto_arguments(path)
                else:
                    output = process.stdout.strip() or process.stderr.strip()
                    info["command_output"] = output.splitlines()[:3]

    return {
        "bundle": str(bundle),
        "bundle_size": bundle.stat().st_size,
        "bundle_sha256": describe(bundle, bundle.name)["sha256"],
        "profile_dir": stem,
        **metadata,
        "native_probes": "passed" if native else "not_run_foreign_target",
        "executables": list(executables.values()),
        "config_files": [describe(directory / name, name) for name in CONFIGS],
        "required_config_files": CONFIGS,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    inventory = commands.add_parser("inventory", prog="ci/release_bundle_inventory.sh")
    inventory.add_argument("-o", "--output", type=Path, required=True)
    inventory.add_argument("--expect-version", help="require this version in every PROFILE.toml")
    smoke = commands.add_parser("smoke", prog="ci/release_bundle_smoke.sh")
    compare = commands.add_parser("compare-native", help="reconcile all five native probe inventories")
    compare.add_argument("--manifest", type=Path, required=True)
    compare.add_argument("--verified-manifest-sha256", required=True,
                         help="manifest_sha256 from release_manifest_signing.py verify")
    compare.add_argument("--native-dir", type=Path, required=True)
    for command in (inventory, smoke):
        command.add_argument("--zstd", type=Path, help="absolute decoder path (default zstd on PATH)")
        command.add_argument("bundles", type=Path, nargs="+", metavar="bundle.tar.zst")
    args = parser.parse_args()
    if args.command == "compare-native":
        try:
            result = compare_native(args.manifest, args.verified_manifest_sha256, args.native_dir)
        except (KeyError, OSError, ValueError, TypeError, contract.ReleaseArtifactError) as exc:
            parser.exit(1, f"[release-bundle] native comparison failed: {exc}\n")
        print(json.dumps(result, indent=2, sort_keys=True))
        return
    if args.zstd is not None and not args.zstd.is_absolute():
        parser.error("--zstd must be an absolute executable path")
    entries = []
    try:
        for bundle in args.bundles:
            with tempfile.TemporaryDirectory(prefix="iroha-release-bundle-") as temp:
                entry = inspect(
                    bundle.resolve(strict=True),
                    Path(temp),
                    zstd=str(args.zstd or "zstd"),
                    version=getattr(args, "expect_version", None),
                    smoke=args.command == "smoke",
                )
            entries.append(entry)
            print(f"[release-bundle] {bundle.name} native probes {entry['native_probes']}", file=sys.stderr)
        if args.command == "inventory":
            now = datetime.datetime.now(datetime.timezone.utc)
            payload = {"generated_at": now.strftime("%Y-%m-%dT%H:%M:%SZ"), "entries": entries}
            args.output.parent.mkdir(parents=True, exist_ok=True)
            with args.output.open("x", encoding="utf-8") as output:
                output.write(json.dumps(payload, indent=2) + "\n")
    except (
        KeyError, OSError, ValueError, tarfile.TarError, subprocess.SubprocessError,
        contract.ReleaseArtifactError,
    ) as exc:
        parser.exit(1, f"[release-bundle] {bundle}: {exc}\n")


if __name__ == "__main__":
    main()
