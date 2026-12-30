#!/usr/bin/env python3
"""Bundle Nexus lane manifests and governance modules for offline distribution.

Requires Python 3.11+ and the checkout's Python SDK sources. Existing output
directories and archives are replaced only with an explicit --force.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import sys
import tarfile
import unicodedata
from contextlib import ExitStack, contextmanager
from dataclasses import dataclass
from hashlib import blake2b, sha256
from pathlib import Path
from tempfile import mkdtemp
from typing import Dict, Iterable, Iterator, Optional, Tuple

if __package__:
    from .lane_registry_manifest import read_manifest
else:
    from lane_registry_manifest import read_manifest


@dataclass(frozen=True)
class ModuleEntry:
    """Represents a governance module definition for the overlay."""

    name: str
    module_type: str
    params: Dict[str, str]


def parse_args(argv: Optional[Iterable[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description=(
            "Create a lane registry bundle containing manifests and an optional governance "
            "catalog overlay so operators can distribute manifests across nodes."
        ),
    )
    parser.add_argument(
        "--manifest",
        action="append",
        required=True,
        help="Path to a lane manifest JSON file (repeatable).",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        required=True,
        help="Directory where bundle contents should be written.",
    )
    parser.add_argument(
        "--bundle-out",
        type=Path,
        help="Optional .tar/.tar.gz/.tar.xz archive path outside the bundle directory.",
    )
    parser.add_argument(
        "--summary-out",
        type=Path,
        help="Summary at the bundle root or a separate external report (default summary.json).",
    )
    parser.add_argument(
        "--default-module",
        help="Default governance module identifier recorded in the overlay.",
    )
    parser.add_argument(
        "--module",
        action="append",
        default=[],
        help=(
            "Governance module spec in the form "
            "'name=<id>,module_type=<type>[,param.<key>=<value>...]' (repeatable)."
        ),
    )
    parser.add_argument(
        "--module-file",
        type=Path,
        action="append",
        default=[],
        help=(
            "Path to a governance catalog overlay JSON file whose entries should be merged "
            "into the generated overlay (repeatable)."
        ),
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help="Replace an existing registry bundle and explicitly named output files.",
    )
    parser.add_argument(
        "--skip-overlay",
        action="store_true",
        help="Skip writing cache/governance_catalog.json even when modules are provided.",
    )
    return parser.parse_args(list(argv) if argv is not None else None)


def parse_module_spec(entry: str) -> ModuleEntry:
    if not entry or "=" not in entry:
        raise ValueError("module spec must contain key=value assignments")
    name: Optional[str] = None
    module_type: Optional[str] = None
    params: Dict[str, str] = {}
    for raw in entry.split(","):
        part = raw.strip()
        if not part:
            continue
        if "=" not in part:
            raise ValueError(f"invalid token `{part}` in module spec `{entry}`")
        key, value = part.split("=", 1)
        key = key.strip()
        value = value.strip()
        if key in {"name"}:
            name = value
        elif key in {"module_type", "type"}:
            module_type = value
        elif key.startswith("param.") or key.startswith("params."):
            param_key = key.split(".", 1)[1]
            if not param_key:
                raise ValueError(f"module spec `{entry}` contains blank param key")
            params[param_key] = value
        else:
            raise ValueError(f"unknown field `{key}` in module spec `{entry}`")
    if not name or not module_type:
        raise ValueError("module spec must include name=<id> and module_type=<type>")
    return ModuleEntry(name=name, module_type=module_type, params=params)


def load_overlay_file(path: Path) -> Dict:
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError(f"overlay file {path} must contain a JSON object")
    modules = data.get("modules", {})
    if modules is not None and not isinstance(modules, dict):
        raise ValueError(f"overlay file {path} has invalid `modules` entry")
    return data


def compute_digests(payload: bytes) -> Tuple[str, str]:
    return sha256(payload).hexdigest(), blake2b(payload, digest_size=32).hexdigest()


def write_manifest(manifest_path: Path, manifests_dir: Path, force: bool) -> Dict:
    alias, payload, privacy_commitments = read_manifest(manifest_path)
    # Core matches the filename stem against the exact catalog alias.
    dest = manifests_dir / f"{alias}.manifest.json"
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.exists() and not force:
        raise FileExistsError(f"manifest destination already exists for lane {alias!r}")
    dest.write_bytes(payload)
    sha_hex, blake_hex = compute_digests(payload)
    return {
        "alias": alias,
        "slug": alias,
        "source": str(manifest_path),
        "path": str(dest),
        "sha256": sha_hex,
        "blake2b": blake_hex,
        "privacy_commitments": privacy_commitments,
    }


def merge_overlay(
    base: Dict[str, Dict],
    overlay: Dict,
) -> None:
    if "default_module" in overlay:
        base["default_module"] = overlay["default_module"]
    modules = overlay.get("modules") or {}
    if not isinstance(modules, dict):
        raise ValueError("overlay modules entry must be an object")
    target_modules = base.setdefault("modules", {})
    for name, module in modules.items():
        if not isinstance(module, dict):
            raise ValueError(f"module `{name}` must be an object")
        module_type = module.get("module_type")
        if not isinstance(module_type, str) or not module_type.strip():
            raise ValueError(f"module `{name}` is missing module_type")
        params = module.get("params", {})
        if params is not None and not isinstance(params, dict):
            raise ValueError(f"module `{name}` params must be an object")
        entry = {
            "module_type": module_type,
            "params": params or {},
        }
        target_modules[name] = entry


def build_overlay(
    args: argparse.Namespace,
) -> Tuple[Optional[Dict], Optional[Path]]:
    overlay: Dict[str, Dict] = {"modules": {}}
    for overlay_path in args.module_file:
        merge_overlay(overlay, load_overlay_file(overlay_path))
    for spec in args.module:
        module_entry = parse_module_spec(spec)
        overlay["modules"][module_entry.name] = {
            "module_type": module_entry.module_type,
            "params": module_entry.params,
        }
    if args.default_module:
        overlay["default_module"] = args.default_module
    if args.skip_overlay or (
        not overlay.get("modules") and "default_module" not in overlay
    ):
        return None, None
    return overlay, Path("cache/governance_catalog.json")


def infer_tar_mode(path: Path) -> str:
    lower = path.name.lower()
    if lower.endswith(".tar.gz") or lower.endswith(".tgz"):
        return "w:gz"
    if lower.endswith(".tar.xz") or lower.endswith(".txz"):
        return "w:xz"
    if lower.endswith(".tar.bz2") or lower.endswith(".tbz2"):
        return "w:bz2"
    if lower.endswith(".tar"):
        return "w"
    raise ValueError(
        f"unsupported archive extension for {path}; use .tar, .tar.gz, .tgz, .tar.xz, or .tar.bz2",
    )


def create_archive(bundle_path: Path, root_dir: Path) -> None:
    """Archive the completed staged directory under its final name."""
    with tarfile.open(bundle_path, infer_tar_mode(bundle_path)) as tar:
        tar.add(root_dir, arcname=root_dir.name)


def destination(raw: Path) -> Path:
    """Reject output links before resolving names for overlap checks."""
    path = raw.expanduser().absolute()
    for entry in (path, *path.parents):
        if entry.is_symlink():
            # macOS exposes its system temporary directories through these aliases.
            if (
                entry != path
                and sys.platform == "darwin"
                and entry in (Path("/var"), Path("/tmp"))
                and entry.resolve() == Path("/private") / entry.name
            ):
                continue
            raise ValueError(f"refusing symlink destination {entry}")
    return path.resolve()


def path_key(path: Path) -> Path:
    """Use portable comparisons even when the destination does not exist yet."""
    return Path(unicodedata.normalize("NFC", str(path)).casefold())


def check_bundle_contents(directory: Path) -> None:
    """Never discard files outside the previous bundle's recorded layout."""
    entries = {item.name: item for item in directory.iterdir()}
    if not entries:
        return
    message = f"refusing to replace unrecognized files in {directory}"
    reports = entries.keys() - {"cache", "manifests"}
    if (
        len(entries) != 3
        or len(reports) != 1
        or any(item.is_symlink() for item in entries.values())
    ):
        raise ValueError(message)
    report = entries[reports.pop()]
    if not report.is_file():
        raise ValueError(message)
    try:
        summary = json.loads(report.read_text(encoding="utf-8"))
        names = {entry["alias"] + ".manifest.json" for entry in summary["manifests"]}
        overlay = summary["governance_overlay"]["path"]
    except (ValueError, KeyError, TypeError) as error:
        raise ValueError(message) from error
    for name, expected in (
        ("manifests", names),
        ("cache", {"governance_catalog.json"} if overlay else set()),
    ):
        files = list(entries[name].iterdir())
        if (
            {item.name for item in files} != expected
            or any(item.is_symlink() or not item.is_file() for item in files)
        ):
            raise ValueError(message)


def validate_outputs(
    outputs: list[Path], inputs: list[Path], force: bool
) -> None:
    """Check all destinations before creating temporary or published files."""
    for index, path in enumerate(outputs):
        if destination(path) != path:
            raise ValueError(f"registry destination changed: {path}")
        key = path_key(path)
        for other in [*inputs, *outputs[:index]]:
            other_key = path_key(other)
            if key.is_relative_to(other_key) or other_key.is_relative_to(key):
                raise ValueError(f"registry paths overlap: {path} and {other}")
        if not path.exists():
            continue
        if not force:
            raise FileExistsError(f"{path} exists (rerun with --force to replace)")
        if index == 0:
            check_bundle_contents(path)
        elif not path.is_file() or path.stat().st_nlink != 1:
            raise ValueError(f"expected a single regular output file at {path}")


@contextmanager
def stage_outputs(outputs: list[Path]) -> Iterator[dict[Path, Path]]:
    """Prepare each artifact beside its destination and undo partial publication."""
    with ExitStack() as cleanup:
        staged = {}
        for target in outputs:
            target.parent.mkdir(parents=True, exist_ok=True)
            folder = Path(mkdtemp(prefix=".lane-registry-", dir=target.parent))
            cleanup.callback(shutil.rmtree, folder)
            incoming = folder / "new"
            incoming.mkdir()
            staged[target] = incoming / target.name
        yield staged

        # Each rename is local to a single filesystem, even for an external
        # archive and report. Keep every previous version until all succeed.
        undo = []
        try:
            for target, prepared in staged.items():
                if target.exists():
                    backup = prepared.parent.parent / "previous"
                    os.replace(target, backup)
                    undo.append((backup, target))
                os.replace(prepared, target)
                undo.append((target, prepared))
        except BaseException as error:
            failures = []
            for source, target in reversed(undo):
                try:
                    os.replace(source, target)
                except OSError as failure:
                    failures.append(str(failure))
            if failures:
                # An unavailable filesystem must not cause backup deletion.
                cleanup.pop_all()
                paths = [str(path.parent.parent) for path in staged.values()]
                raise OSError(f"rollback incomplete, retained {paths}: {failures}") from error
            raise


def write_summary(path: Path, summary: Dict) -> None:
    """Write a single staged copy of a registry report."""
    path.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")


def bundle_registry(args: argparse.Namespace) -> Dict:
    output_dir = destination(args.output_dir)
    report = destination(args.summary_out or output_dir / "summary.json")
    archive = destination(args.bundle_out) if args.bundle_out else None
    internal = report.parent == output_dir
    outputs = [output_dir]
    if internal:
        if report.name.casefold() in {"manifests", "cache"}:
            raise ValueError("summary name conflicts with a bundle directory")
    else:
        outputs.append(report)
    if archive:
        infer_tar_mode(archive)
        outputs.append(archive)
    sources = [Path(name).expanduser().resolve() for name in args.manifest]
    inputs = sources + [path.resolve() for path in args.module_file]
    validate_outputs(outputs, inputs, args.force)
    overlay, overlay_path = build_overlay(args)

    with stage_outputs(outputs) as staged:
        root = staged[output_dir]
        root.mkdir()
        records = []
        for source in sources:
            record = write_manifest(source, root / "manifests", force=False)
            record["path"] = str(Path(record["path"]).relative_to(root))
            records.append(record)
        (root / "cache").mkdir()
        if overlay and overlay_path:
            write_summary(root / overlay_path, overlay)

        summary = {
            "output_dir": str(output_dir),
            "manifests": records,
            "governance_overlay": {
                "path": str(overlay_path) if overlay_path else None,
                "default_module": overlay.get("default_module") if overlay else None,
                "modules": overlay.get("modules") if overlay else {},
            },
            "bundle_path": None,
        }
        portable = root / (report.name if internal else "summary.json")
        write_summary(portable, summary)
        if archive:
            create_archive(staged[archive], root)
            summary["bundle_path"] = str(archive)
            write_summary(portable, summary)

        if not internal:
            for record in records:
                record["path"] = str(output_dir / record["path"])
            if overlay_path:
                summary["governance_overlay"]["path"] = str(output_dir / overlay_path)
            write_summary(staged[report], summary)

        # Check again after staging, before replacing any named output.
        validate_outputs(outputs, inputs, args.force)
    return summary


def main(argv: Optional[Iterable[str]] = None) -> int:
    args = parse_args(argv)
    try:
        summary = bundle_registry(args)
    except (OSError, ValueError, tarfile.TarError) as error:
        print(f"[nexus] registry bundle failed: {error}", file=sys.stderr)
        return 1
    print(f"[nexus] registry bundle written to {summary['output_dir']}")
    if summary.get("bundle_path"):
        print(f"[nexus] archive written to {summary['bundle_path']}")
    return 0


if __name__ == "__main__":  # pragma: no cover - CLI entry point
    raise SystemExit(main())
