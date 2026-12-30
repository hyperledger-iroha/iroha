"""Exercise the exact registry bytes delivered in an offline distribution archive."""

import io
import json
from pathlib import Path
import tarfile

import pytest

from scripts.nexus import lane_registry_bundle as bundle
from scripts.nexus import lane_registry_verify as verify


SOURCE = Path(__file__).resolve().parents[2] / "fixtures/nexus/registry_bundle/manifests/payments.manifest.json"


def registry(tmp_path, *, archive=True, summary=None):
    output = tmp_path / "registry"
    args = ["--manifest", str(SOURCE), "--output-dir", str(output),
            "--module", "name=parliament,module_type=parliament"]
    if archive:
        args.extend(["--bundle-out", str(tmp_path / "registry.tar")])
    if summary is not None:
        args.extend(["--summary-out", str(summary)])
    assert bundle.main(args) == 0
    return output


def test_archive_requirement_handles_unarchived_bundles(tmp_path):
    args = ["--bundle-dir", str(registry(tmp_path, archive=False))]
    assert verify.main(args) == 0
    assert verify.main([*args, "--require-archive"]) == 1
    assert verify.main([*args, "--verify-archive"]) == 1


@pytest.mark.parametrize("external", [False, True])
def test_archive_matches_custom_summary_location(tmp_path, external):
    summary = (tmp_path if external else tmp_path / "registry") / "review.json"
    registry(tmp_path, summary=summary)
    assert verify.main(["--summary", str(summary), "--verify-archive"]) == 0


@pytest.mark.parametrize("file_name", ["payments.manifest.json", "governance_catalog.json", "summary.json"])
@pytest.mark.parametrize("change", ["replace", "duplicate", "omit"])
def test_deep_check_requires_one_exact_copy_of_each_file(tmp_path, file_name, change):
    output = registry(tmp_path)
    archive = tmp_path / "registry.tar"
    args = ["--bundle-dir", str(output), "--verify-archive"]
    assert verify.main(args) == 0
    with tarfile.open(archive) as original, tarfile.open(tmp_path / "copy.tar", "w") as changed:
        for item in original:
            if item.isdir():
                changed.addfile(item)
                continue
            data = original.extractfile(item).read()
            if Path(item.name).name == file_name:
                if change == "omit":
                    continue
                if change == "duplicate":
                    changed.addfile(item, io.BytesIO(data))
                else:
                    data = bytes([data[0] ^ 1]) + data[1:]
            changed.addfile(item, io.BytesIO(data))
    (tmp_path / "copy.tar").replace(archive)
    assert verify.main(args) == 1


@pytest.mark.parametrize("change", ["duplicate_key", "duplicate_lane", "wrong_overlay", "empty_path"])
def test_summary_requires_one_unambiguous_registry(tmp_path, change):
    output = registry(tmp_path)
    path = output / "summary.json"
    value = json.loads(path.read_bytes())
    if change == "duplicate_key":
        body = '{"manifests": [],' + json.dumps(value)[1:]
    else:
        if change == "duplicate_lane":
            value["manifests"].append(value["manifests"][0])
        elif change == "wrong_overlay":
            value["governance_overlay"]["modules"] = {}
        else:
            value["bundle_path"] = ""
        body = json.dumps(value)
    path.write_text(body)
    assert verify.main(["--bundle-dir", str(output)]) == 1
