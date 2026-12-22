"""Exercise the offline SDK, registry shell entry point and distributed bundle."""

from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tomllib

import pytest

from scripts.nexus import lane_registry_bundle as bundle
from scripts.nexus import lane_registry_verify as verify


ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "fixtures/nexus/registry_bundle/manifests/payments.manifest.json"
ALIAS = "Payments-USD.Pilot"


@pytest.mark.parametrize("faults", [1, 2, 10])
def test_offline_committee_round_trip(tmp_path: Path, faults: int) -> None:
    """Carry the catalog committee and exact alias through a relocated distribution."""
    inputs = tmp_path / "inputs"
    validators = json.loads(FIXTURE.read_bytes())["validators"]
    # Additional rows exercise source shape and sizing only. The node owns admission.
    validators.extend(
        {"validator": f"account-{i}", "peer_id": f"peer-{i}"}
        for i in range(len(validators), 3 * faults + 1)
    )
    validators[0]["torii_url"] = "https://validator.example/torii"
    source = tmp_path / "validators.jsonl"
    source.write_text("".join(json.dumps(row) + "\n" for row in validators), encoding="utf-8")
    subprocess.run(
        [
            sys.executable, str(ROOT / "scripts/nexus/lane_bootstrap.py"),
            "--validators-file", str(source), "--lane-alias", ALIAS, "--lane-id", "3",
            "--dataspace-alias", "paynet", "--dataspace-hash", "01" * 32,
            "--governance-module", "parliament", "--settlement-handle", "xor_global",
            "--output-dir", str(inputs),
        ],
        check=True,
    )
    catalog = tomllib.loads(next(inputs.glob("*.toml")).read_text(encoding="utf-8"))
    assert catalog["nexus"]["dataspace_catalog"][0]["fault_tolerance"] == faults
    manifest = inputs / f"{ALIAS}.manifest.json"
    original = manifest.read_bytes()
    assert json.loads(original)["validators"] == validators
    assert json.loads(original)["quorum"] == 2 * faults + 1

    output = tmp_path / "distribution"
    archive = tmp_path / "registry.tar.gz"
    command = [
        "bash", str(ROOT / "scripts/nexus_lane_registry_bundle.sh"),
        "--manifest", str(manifest), "--output-dir", str(output), "--bundle-out", str(archive),
    ]
    if faults == 1:
        command.extend(["--module", "name=parliament,module_type=parliament"])
    subprocess.run(command, check=True, env={**os.environ, "PYTHON": sys.executable})
    assert verify.main(["--bundle-dir", str(output), "--verify-archive"]) == 0
    archive_path = f"{output.name}/manifests/{ALIAS}.manifest.json"
    with tarfile.open(archive, "r:gz") as contents:
        assert contents.extractfile(archive_path).read() == original
    moved = output.rename(tmp_path / "validator")
    assert verify.main(["--bundle-dir", str(moved), "--verify-archive"]) == 0
    assert (moved / "manifests" / manifest.name).read_bytes() == original


@pytest.mark.parametrize(
    "invalid",
    [
        {"lane": "../other"},
        {"lane": " padded "},
        {"version": True},
        {"fault_tolerance": 1},
        {"hooks": {"admission": {"allow": True}}},
        {"hooks": {"runtime_upgrade": {"admission": True}}},
        {"quorum": 0},
        {"quorum": True},
        {"quorum": 5},
    ],
)
def test_invalid_native_source_rejected_before_copy(tmp_path: Path, invalid: dict) -> None:
    source = tmp_path / "source.json"
    source.write_text(json.dumps({**json.loads(FIXTURE.read_bytes()), **invalid}), encoding="utf-8")
    output = tmp_path / "manifests"
    with pytest.raises(ValueError):
        bundle.write_manifest(source, output, False)
    assert not output.exists()


@pytest.mark.parametrize(
    ("invalid", "reason"),
    [
        (["account"], "must be a validator and peer_id mapping"),
        ([{"validator": "account"}], r"validators\[0\]\.peer_id must be non-empty"),
        ([{"validator": "account", "peer_id": "peer", "weight": 3}], "must be a validator and peer_id mapping"),
        ([{"validator": "account", "peer_id": "peer", "torii_url": "relative"}], "torii_url must be an absolute"),
        ([{"validator": "a", "peer_id": "p"}, {"validator": "b", "peer_id": "p"}], "duplicate peer_id"),
        ([{"validator": "a", "peer_id": "p"}, {"validator": "a", "peer_id": "q"}], "duplicate validator"),
    ],
)
def test_invalid_validator_bindings_rejected_before_copy(tmp_path: Path, invalid: list, reason: str) -> None:
    manifest = json.loads(FIXTURE.read_bytes())
    # Keep the quorum valid so only the malformed binding can cause rejection.
    manifest["validators"][: len(invalid)] = invalid
    assert len(manifest["validators"]) == 4 and manifest["quorum"] == 3
    source = tmp_path / "source.json"
    source.write_text(json.dumps(manifest), encoding="utf-8")
    output = tmp_path / "manifests"
    with pytest.raises(ValueError, match=reason):
        bundle.write_manifest(source, output, False)
    assert not output.exists()


def test_duplicate_fields_and_oversized_sources_are_refused(tmp_path: Path) -> None:
    source = tmp_path / "source.json"
    source.write_bytes(b'{"lane":"Alpha","lane":"Beta"}')
    with pytest.raises(ValueError, match="duplicate manifest field"):
        bundle.write_manifest(source, tmp_path, False)
    source.write_bytes(b'{"lane":"Alpha"}' + b" " * (256 * 1024))
    with pytest.raises(ValueError, match="source limit"):
        bundle.write_manifest(source, tmp_path, False)


def test_exact_filename_and_native_binding_required_on_verify(tmp_path: Path) -> None:
    output = tmp_path / "registry"
    assert bundle.main(["--manifest", str(FIXTURE), "--output-dir", str(output)]) == 0
    summary_path = output / "summary.json"
    summary = json.loads(summary_path.read_bytes())
    record = summary["manifests"][0]
    manifest = output / record["path"]
    renamed = manifest.rename(manifest.with_name("other.manifest.json"))
    record["path"] = str(renamed)
    summary_path.write_text(json.dumps(summary), encoding="utf-8")
    assert verify.main(["--bundle-dir", str(output)]) == 1

    renamed.rename(manifest)
    record["path"] = str(manifest)
    invalid = json.loads(manifest.read_bytes())
    invalid["validators"] = [entry["validator"] for entry in invalid["validators"]]
    manifest.write_text(json.dumps(invalid), encoding="utf-8")
    record["sha256"], record["blake2b"] = bundle.compute_digests(manifest.read_bytes())
    summary_path.write_text(json.dumps(summary), encoding="utf-8")
    assert verify.main(["--bundle-dir", str(output)]) == 1


def test_force_does_not_replace_another_manifest_in_the_same_bundle(tmp_path: Path) -> None:
    output = tmp_path / "registry"
    assert bundle.main(["--manifest", str(FIXTURE), "--output-dir", str(output)]) == 0
    previous = (output / "summary.json").read_bytes()
    assert bundle.main([
        "--manifest", str(FIXTURE), "--manifest", str(FIXTURE),
        "--output-dir", str(output), "--force",
    ]) == 1
    assert (output / "summary.json").read_bytes() == previous
    assert verify.main(["--bundle-dir", str(output)]) == 0
    assert bundle.main([
        "--manifest", str(output / "manifests" / FIXTURE.name),
        "--output-dir", str(output), "--force",
    ]) == 1
    assert verify.main(["--bundle-dir", str(output)]) == 0
    replacement = FIXTURE.with_name("governance.manifest.json")
    assert bundle.main([
        "--manifest", str(replacement), "--output-dir", str(output), "--force",
    ]) == 0
    assert verify.main(["--bundle-dir", str(output)]) == 0
    assert not (output / "manifests" / FIXTURE.name).exists()


def publication_args(root: Path, source: Path = FIXTURE) -> list[str]:
    return [
        "--manifest", str(source),
        "--module", "name=parliament,module_type=parliament",
        "--output-dir", str(root / "registry"),
        "--summary-out", str(root / "reports" / "review.json"),
        "--bundle-out", str(root / "archives" / "release.tar"),
    ]


def file_contents(root: Path) -> dict[Path, bytes]:
    return {path.relative_to(root): path.read_bytes() for path in root.rglob("*") if path.is_file()}


@pytest.mark.parametrize("external", [False, True])
def test_custom_reports_and_portable_archive(tmp_path: Path, external: bool) -> None:
    output = tmp_path / "registry"
    report = (tmp_path / "reports" if external else output) / "review.json"
    args = publication_args(tmp_path)
    args[args.index("--summary-out") + 1] = str(report)
    assert bundle.main(args) == 0

    local = json.loads(report.read_bytes())
    assert Path(local["manifests"][0]["path"]).is_absolute() == external
    assert Path(local["governance_overlay"]["path"]).is_absolute() == external
    portable = output / ("summary.json" if external else "review.json")
    expected = json.loads(portable.read_bytes())
    assert expected["manifests"][0]["path"] == "manifests/payments.manifest.json"
    assert expected["governance_overlay"]["path"] == "cache/governance_catalog.json"
    assert expected["bundle_path"] == local["bundle_path"]
    with tarfile.open(local["bundle_path"]) as archive:
        shipped = json.loads(archive.extractfile(f"registry/{portable.name}").read())
    assert shipped == dict(expected, bundle_path=None)
    assert verify.main(["--summary", str(report), "--verify-archive"]) == 0


@pytest.mark.parametrize("existing", [False, True])
@pytest.mark.parametrize("failed_target", ["registry", "review.json", "release.tar"])
def test_failed_publication_undoes_every_rename(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, existing: bool, failed_target: str
) -> None:
    if existing:
        assert bundle.main(publication_args(tmp_path)) == 0
    previous = file_contents(tmp_path)
    replace = os.replace
    failures = []

    def refuse_once(source: Path, target: Path) -> None:
        if target.name == failed_target and source.parent.name == "new" and not failures:
            failures.append(target)
            raise OSError("test publication failure")
        replace(source, target)

    monkeypatch.setattr(bundle.os, "replace", refuse_once)
    new_source = FIXTURE.with_name("governance.manifest.json")
    assert bundle.main([*publication_args(tmp_path, new_source), "--force"]) == 1
    assert len(failures) == 1
    assert file_contents(tmp_path) == previous
    assert not list(tmp_path.rglob(".lane-registry-*"))


@pytest.mark.parametrize("failed_step", ["overlay", "archive", "external_report"])
def test_staging_failure_preserves_the_existing_registry(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, failed_step: str
) -> None:
    assert bundle.main(publication_args(tmp_path)) == 0
    previous = file_contents(tmp_path)
    write = bundle.write_summary

    def fail_write(path: Path, value: dict) -> None:
        write(path, value)
        if path.name == ("review.json" if failed_step == "external_report" else "governance_catalog.json"):
            raise OSError("test write failure")

    def fail_archive(path: Path, root: Path) -> None:
        path.write_bytes(b"partial")
        raise OSError("test archive failure")

    if failed_step == "archive":
        monkeypatch.setattr(bundle, "create_archive", fail_archive)
    else:
        monkeypatch.setattr(bundle, "write_summary", fail_write)
    new_source = FIXTURE.with_name("governance.manifest.json")
    assert bundle.main([*publication_args(tmp_path, new_source), "--force"]) == 1
    assert file_contents(tmp_path) == previous
    assert not list(tmp_path.rglob(".lane-registry-*"))


@pytest.mark.parametrize(
    ("flag", "relative"),
    [
        ("--summary-out", "registry/manifests/custom.json"),
        ("--summary-out", "registry/cache/governance_catalog.json"),
        ("--summary-out", "registry/cache"),
        ("--summary-out", "registry"),
        ("--summary-out", "archives/release.tar"),
        ("--summary-out", "source.tar"),
        ("--summary-out", "overlay.json"),
        ("--bundle-out", "source.tar"),
        ("--bundle-out", "registry/release.tar"),
        ("--bundle-out", "registry/cache/archive.tar"),
        ("--bundle-out", "registry.bad-format"),
    ],
)
def test_force_refuses_overlapping_publication_paths(tmp_path: Path, flag: str, relative: str) -> None:
    source = tmp_path / "source.tar"
    source.write_bytes(FIXTURE.read_bytes())
    overlay = tmp_path / "overlay.json"
    overlay.write_text('{"modules": {}}', encoding="utf-8")
    args = [*publication_args(tmp_path, source), "--module-file", str(overlay), "--force"]
    args[args.index(flag) + 1] = str(tmp_path / relative)
    previous = file_contents(tmp_path)
    assert bundle.main(args) == 1
    assert file_contents(tmp_path) == previous


@pytest.mark.parametrize("relative", ["registry", "archives/release.tar", "reports/review.json", "reports"])
def test_force_refuses_symlinks(tmp_path: Path, relative: str) -> None:
    target = tmp_path / "other"
    directory = relative in {"registry", "reports"}
    if directory:
        target.mkdir()
    else:
        target.write_bytes(b"unrelated")
    link = tmp_path / relative
    link.parent.mkdir(exist_ok=True)
    link.symlink_to(target, target_is_directory=directory)
    previous = file_contents(tmp_path)
    assert bundle.main([*publication_args(tmp_path), "--force"]) == 1
    assert link.is_symlink()
    assert file_contents(tmp_path) == previous


@pytest.mark.parametrize("extra", ["unrelated.txt", "cache/local.json", "manifests/other.manifest.json"])
def test_force_refuses_to_discard_extra_files(tmp_path: Path, extra: str) -> None:
    assert bundle.main(publication_args(tmp_path)) == 0
    (tmp_path / "registry" / extra).write_bytes(b"unrelated")
    previous = file_contents(tmp_path)
    assert bundle.main([*publication_args(tmp_path), "--force"]) == 1
    assert file_contents(tmp_path) == previous
