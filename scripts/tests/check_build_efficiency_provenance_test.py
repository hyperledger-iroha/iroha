"""Tests for the fail-closed build-efficiency Git provenance guard."""

from __future__ import annotations

import base64
import copy
import hashlib
import importlib.util
import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest


MODULE_PATH = Path(__file__).resolve().parents[1] / "check_build_efficiency_provenance.py"
MANIFEST_PATH = Path(__file__).resolve().parents[2] / "ci" / "build_efficiency_provenance.json"
SPEC = importlib.util.spec_from_file_location("check_build_efficiency_provenance", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def load_manifest() -> dict[str, Any]:
    """Load an independent copy of the checked-in fixture."""
    return json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))


def armor_signature(fingerprint: str, key_id: str) -> str:
    """Build a small structurally valid v4 OpenPGP signature packet."""
    hashed = bytes([22, 33, 4]) + bytes.fromhex(fingerprint)
    unhashed = bytes([9, 16]) + bytes.fromhex(key_id)
    body = (
        bytes([4, 0, 22, 10])
        + len(hashed).to_bytes(2, "big")
        + hashed
        + len(unhashed).to_bytes(2, "big")
        + unhashed
        + b"\x00\x00"
    )
    packet = bytes([0x88, len(body)]) + body
    checksum = MODULE._crc24(packet).to_bytes(3, "big")
    return "\n".join(
        [
            "-----BEGIN PGP SIGNATURE-----",
            "",
            base64.b64encode(packet).decode("ascii"),
            "=" + base64.b64encode(checksum).decode("ascii"),
            "-----END PGP SIGNATURE-----",
        ]
    )


def commit_bytes(record: dict[str, Any], signature: str | None = None) -> bytes:
    """Build commit bytes whose relevant headers match a manifest record."""
    lines = [f"tree {record['tree']}"]
    lines.extend(f"parent {parent}" for parent in record["parents"])
    if signature is not None:
        signature_lines = signature.splitlines()
        lines.append(f"gpgsig {signature_lines[0]}")
        lines.extend(f" {line}" for line in signature_lines[1:])
    lines.extend(
        [
            "author Fixture <fixture@example.invalid> 0 +0000",
            "committer Fixture <fixture@example.invalid> 0 +0000",
            "",
            "fixture",
            "",
        ]
    )
    return "\n".join(lines).encode("utf-8")


class FakeObjectStore:
    """A deterministic in-memory object layer for mutation tests."""

    def __init__(self, manifest: dict[str, Any]) -> None:
        self.manifest = copy.deepcopy(manifest)
        self.format = "sha1"
        self.head_oid = manifest["lineage"]["signed_lock_anchor"]["commit"]
        self.false_ancestry: tuple[str, str] | None = None
        signature = manifest["signed_lock_anchor"]["signature"]
        armor = armor_signature(signature["issuer_fingerprint"], signature["issuer_key_id"])
        self.commits: dict[str, bytes] = {}
        for role, record in manifest["lineage"].items():
            self.commits[record["commit"]] = commit_bytes(
                record, armor if role == "signed_lock_anchor" else None
            )
            for parent in record["parents"]:
                self.commits.setdefault(parent, b"fixture parent")
        self.entries: dict[tuple[str, str], Any] = {}
        donor = manifest["lineage"]["donor"]["commit"]
        integration = manifest["lineage"]["protected_integration"]["commit"]
        for selected in manifest["selected_paths"]:
            for commit, state_name in (
                (donor, "donor"),
                (integration, "protected_integration"),
            ):
                state = selected[state_name]
                if state is not None:
                    self.entries[(commit, selected["path"])] = MODULE.TreeEntry(
                        mode=state["mode"],
                        object_type="blob",
                        oid=state["blob"],
                        path=selected["path"],
                    )
        lock = manifest["signed_lock_anchor"]["cargo_lock"]
        lock_entry = MODULE.TreeEntry(
            mode=lock["mode"],
            object_type="blob",
            oid=lock["blob"],
            path=lock["path"],
        )
        anchor = manifest["lineage"]["signed_lock_anchor"]["commit"]
        self.entries[(anchor, lock["path"])] = lock_entry
        self.lock_bytes = b"fixture Cargo.lock\n"

    def object_format(self) -> str:
        return self.format

    def head(self) -> str:
        return self.head_oid

    def object_bytes(self, oid: str, expected_type: str) -> bytes:
        if expected_type == "commit":
            return self.commits.get(oid, b"fixture commit")
        if expected_type == "tree":
            return b""
        if expected_type == "blob":
            lock_oid = self.manifest["signed_lock_anchor"]["cargo_lock"]["blob"]
            return self.lock_bytes if oid == lock_oid else b"fixture blob\n"
        raise AssertionError(expected_type)

    def tree_entries(self, _commit: str) -> list[Any]:
        raise AssertionError("historical counts are supplied by the fixture")

    def blob_bytes_many(self, _oids: list[str]) -> dict[str, bytes]:
        raise AssertionError("historical counts are supplied by the fixture")

    def tree_entry(self, commit: str, path: str) -> Any:
        return self.entries.get((commit, path))

    def is_ancestor(self, ancestor: str, descendant: str) -> bool:
        return self.false_ancestry != (ancestor, descendant)




def prepare_valid_fixture(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> tuple[dict[str, Any], FakeObjectStore]:
    """Prepare a valid manifest and mocked object graph."""
    manifest = load_manifest()
    store = FakeObjectStore(manifest)
    lock = manifest["signed_lock_anchor"]["cargo_lock"]
    lock["bytes"] = len(store.lock_bytes)
    lock["sha256"] = hashlib.sha256(store.lock_bytes).hexdigest()
    monkeypatch.setattr(MODULE, "verify_object_id", lambda *_args: None)

    counts = {
        record["commit"]: (record["rust"]["paths"], record["rust"]["lines"])
        for record in manifest["lineage"].values()
    }
    monkeypatch.setattr(
        MODULE,
        "historical_rust_count",
        lambda _store, commit, _prefixes, _cache: counts[commit],
    )
    return manifest, store


def test_checked_in_manifest_has_the_complete_strict_schema() -> None:
    manifest = MODULE.strict_json_file(MANIFEST_PATH, "manifest")

    MODULE.validate_manifest_schema(manifest)

    assert len(manifest["selected_paths"]) == 14
    assert manifest["signed_lock_anchor"]["signature"]["cryptographic_signer_authentication"] is False


def test_valid_mocked_object_graph_passes(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)

    report = MODULE.validate_provenance(tmp_path, manifest, store)

    assert report == {
        "roles": 5,
        "selected_paths": 14,
        "historical_rust_paths": 19_456,
        "historical_cargo_lock_bytes": len(store.lock_bytes),
        "head_cargo_lock_blob": manifest["signed_lock_anchor"]["cargo_lock"]["blob"],
        "head_cargo_lock_bytes": len(store.lock_bytes),
        "head_cargo_lock_sha256": hashlib.sha256(store.lock_bytes).hexdigest(),
    }


@pytest.mark.parametrize(
    "mutation",
    [
        lambda payload: payload.update({"unexpected": True}),
        lambda payload: payload["lineage"]["donor"].update({"unexpected": True}),
        lambda payload: payload["lineage"]["donor"].update({"commit": "0" * 40}),
        lambda payload: payload["selected_paths"].pop(),
        lambda payload: payload["selected_paths"].reverse(),
        lambda payload: payload["selected_paths"][0].update({"path": "../escape"}),
        lambda payload: payload["selected_paths"][0].update({"origin": "protected_integration"}),
        lambda payload: payload["selected_paths"][0]["donor"].update({"mode": "120000"}),
        lambda payload: payload["signed_lock_anchor"]["signature"].update(
            {"cryptographic_signer_authentication": True}
        ),
        lambda payload: payload["historical_source_budget"].update({"production_limit": 5_001}),
        lambda payload: payload["historical_source_budget"].update({"test_limit": 3_001}),
        lambda payload: payload["historical_source_budget"].update({"ceiling": 1}),
        lambda payload: payload["historical_source_budget"]["excluded_prefixes"].reverse(),
    ],
)
def test_schema_mutations_fail_closed(mutation: Any) -> None:
    manifest = load_manifest()
    mutation(manifest)

    with pytest.raises(MODULE.ProvenanceError):
        MODULE.validate_manifest_schema(manifest)


def test_duplicate_json_keys_are_rejected() -> None:
    with pytest.raises(MODULE.ProvenanceError, match="duplicate JSON key"):
        MODULE.strict_json_loads('{"schema_version": 1, "schema_version": 1}', "fixture")


def test_sanitized_git_environment_drops_injected_git_controls() -> None:
    sanitized = MODULE.sanitized_git_environment(
        {
            "PATH": "/usr/bin",
            "GIT_DIR": "/attacker/repository",
            "GIT_GRAFT_FILE": "/attacker/grafts",
            "GIT_WORK_TREE": "/attacker/worktree",
            "GIT_CONFIG_COUNT": "1",
            "GIT_CONFIG_KEY_0": "core.fsmonitor",
            "GIT_CONFIG_VALUE_0": "attacker",
            "XDG_CONFIG_HOME": "/attacker/config",
        }
    )

    assert sanitized["PATH"] == "/usr/bin"
    assert sanitized["GIT_NO_LAZY_FETCH"] == "1"
    assert sanitized["GIT_NO_REPLACE_OBJECTS"] == "1"
    assert sanitized["GIT_CONFIG_NOSYSTEM"] == "1"
    assert "GIT_DIR" not in sanitized
    assert sanitized["GIT_GRAFT_FILE"] == os.devnull
    assert "GIT_WORK_TREE" not in sanitized
    assert "GIT_CONFIG_COUNT" not in sanitized
    assert "GIT_CONFIG_KEY_0" not in sanitized
    assert "GIT_CONFIG_VALUE_0" not in sanitized
    assert "XDG_CONFIG_HOME" not in sanitized


def test_git_object_hash_verification_rejects_changed_bytes() -> None:
    payload = b"pinned bytes"
    oid = MODULE.git_object_id("blob", payload)

    MODULE.verify_object_id(oid, "blob", payload)
    with pytest.raises(MODULE.ProvenanceError, match="unexpected id"):
        MODULE.verify_object_id(oid, "blob", payload + b"!")


def test_historical_rust_count_matches_source_budget_semantics() -> None:
    first = b"one\n\nthree\n"
    second = b"four\r\nfive"
    ignored = b"not governed\n"
    first_oid = MODULE.git_object_id("blob", first)
    second_oid = MODULE.git_object_id("blob", second)
    ignored_oid = MODULE.git_object_id("blob", ignored)

    class RustStore:
        def tree_entries(self, _commit: str) -> list[Any]:
            return [
                MODULE.TreeEntry("100644", "blob", first_oid, "crates/a.rs"),
                MODULE.TreeEntry("100755", "blob", second_oid, "scripts/b.rs"),
                MODULE.TreeEntry("100644", "blob", ignored_oid, "vendor/c.rs"),
                MODULE.TreeEntry("100644", "blob", ignored_oid, "scripts/helper.py"),
            ]

        def blob_bytes_many(self, oids: list[str]) -> dict[str, bytes]:
            blobs = {first_oid: first, second_oid: second, ignored_oid: ignored}
            return {oid: blobs[oid] for oid in dict.fromkeys(oids)}

    assert MODULE.historical_rust_count(
        RustStore(), "0" * 40, ("vendor/",), {}
    ) == (2, 5)


def test_openpgp_issuer_is_structural_only() -> None:
    fingerprint = "9d1c8bfa5a0c1fef5a8b1e5f552c2d0fd7c40beb"
    key_id = fingerprint[-16:]
    armor = armor_signature(fingerprint, key_id)

    MODULE.verify_openpgp_issuer_structure(armor, fingerprint, key_id)

    different_fingerprint = "0" * 24 + key_id
    with pytest.raises(MODULE.ProvenanceError, match="fingerprint"):
        MODULE.verify_openpgp_issuer_structure(armor, different_fingerprint, key_id)


def test_openpgp_crc_mutation_is_rejected() -> None:
    fingerprint = "9d1c8bfa5a0c1fef5a8b1e5f552c2d0fd7c40beb"
    armor = armor_signature(fingerprint, fingerprint[-16:])
    lines = armor.splitlines()
    lines[-2] = "=AAAA"

    with pytest.raises(MODULE.ProvenanceError, match="CRC-24"):
        MODULE.verify_openpgp_issuer_structure(
            "\n".join(lines), fingerprint, fingerprint[-16:]
        )


def test_commit_tree_mutation_is_rejected(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)
    manifest["lineage"]["donor"]["tree"] = "f" * 40

    with pytest.raises(MODULE.ProvenanceError, match="commit records"):
        MODULE.validate_provenance(tmp_path, manifest, store)


def test_ordered_parent_mutation_is_rejected(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)
    manifest["lineage"]["donor"]["parents"].reverse()

    with pytest.raises(MODULE.ProvenanceError, match="ordered parents"):
        MODULE.validate_provenance(tmp_path, manifest, store)


def test_ancestry_mutation_is_rejected(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)
    donor = manifest["lineage"]["donor"]["commit"]
    integration = manifest["lineage"]["protected_integration"]["commit"]
    store.false_ancestry = (donor, integration)

    with pytest.raises(MODULE.ProvenanceError, match="donor -> protected_integration"):
        MODULE.validate_provenance(tmp_path, manifest, store)


def test_exact_promotion_evidence_is_only_used_for_the_head_ancestry_edge(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)
    anchor = manifest["lineage"]["signed_lock_anchor"]["commit"]
    store.false_ancestry = (anchor, store.head_oid)
    calls = []

    def verify_snapshot(evidence_store: FakeObjectStore, start: str, end: str) -> bool:
        calls.append((evidence_store, start, end))
        return True

    monkeypatch.setattr(MODULE, "verify_main_promotion_lineage", verify_snapshot)

    MODULE.validate_provenance(tmp_path, manifest, store)
    assert calls == [(store, anchor, store.head_oid)]


def run_fixture_git(root: Path, *args: str, payload: bytes | None = None) -> str:
    """Use Git to construct real objects for a local verification graph."""
    result = subprocess.run(
        ["git", "-C", str(root), *args],
        input=payload,
        capture_output=True,
        check=True,
    )
    return result.stdout.decode("ascii").strip()


def promotion_fixture(
    root: Path, monkeypatch: pytest.MonkeyPatch, case: str
) -> tuple[Any, str, str, str, str]:
    """Create real squash, descendant, and GitHub checkout graphs."""
    run_fixture_git(root, "init", "-q", "--object-format=sha1")
    empty_tree = run_fixture_git(root, "mktree", payload=b"")
    blob = run_fixture_git(root, "hash-object", "-w", "--stdin", payload=b"checkout content\n")
    source_tree = run_fixture_git(
        root, "mktree", payload=f"100644 blob {blob}\tcheckout.txt\n".encode("ascii")
    )

    def commit(tree: str, parents: tuple[str, ...], message: str) -> str:
        headers = [f"tree {tree}", *(f"parent {parent}" for parent in parents)]
        headers += [
            "author Fixture <fixture@example.invalid> 0 +0000",
            "committer Fixture <fixture@example.invalid> 0 +0000",
        ]
        raw = ("\n".join(headers) + "\n\n" + message + "\n").encode("ascii")
        return run_fixture_git(root, "hash-object", "-t", "commit", "-w", "--stdin", payload=raw)

    base = commit(empty_tree, (), "Pinned main")
    anchor = commit(empty_tree, (base,), "Lock anchor")
    known_source = commit(source_tree, (anchor,), "Source candidate")
    foreign_source = commit(source_tree, (base,), "Unrelated source")
    source = {
        "foreign": foreign_source,
        "missing": "f" * 40,
        "blob": blob,
        "abbreviated": known_source[:10],
    }.get(case, known_source)
    trailer = f"Iroha-Source-Commit: {source}"
    message = f"Promote source to main\n\n{trailer}\nSigned-off-by: Fixture <fixture@example.invalid>"
    if case == "duplicated":
        message += f"\n{trailer}"
    if case == "body":
        message += "\n\nA later paragraph"
    parents = (foreign_source,) if case == "foreign-parent" else (base,)
    snapshot = commit(empty_tree if case == "changed-tree" else source_tree, parents, message)
    main_tip = commit(empty_tree, (base,), "Another main descendant")
    if case == "unrelated-side-parent":
        head = commit(source_tree, (main_tip, snapshot), "Merge from unrelated main")
    elif case == "valid-descendant":
        head = commit(empty_tree, (snapshot,), "Later main change")
    else:
        tip = commit(source_tree, (snapshot,), "Metadata-only PR tip")
        wrapper_tree = empty_tree if case == "changed-wrapper-tree" else source_tree
        head = commit(wrapper_tree, (base, tip), "Synthetic GitHub merge")

    monkeypatch.setattr(MODULE, "MAIN_PROMOTION_PARENT", base)
    store = MODULE.GitObjectStore(root)
    assert not store.is_ancestor(anchor, head)
    return store, anchor, head, snapshot, foreign_source


def test_exact_tree_snapshot_behind_synthetic_merge_preserves_lineage(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    store, anchor, head, _, _ = promotion_fixture(tmp_path, monkeypatch, "valid")

    assert MODULE.verify_main_promotion_lineage(store, anchor, head)


@pytest.mark.parametrize(
    "case",
    [
        "changed-tree", "foreign", "foreign-parent", "abbreviated", "duplicated",
        "body", "changed-wrapper-tree", "unrelated-side-parent",
    ],
)
def test_unproven_snapshot_cannot_supply_lineage(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, case: str
) -> None:
    store, anchor, head, _, _ = promotion_fixture(tmp_path, monkeypatch, case)

    assert not MODULE.verify_main_promotion_lineage(store, anchor, head)


@pytest.mark.parametrize(("case", "message"), [("missing", "cat-file"), ("blob", "expected 'commit'")])
def test_promotion_source_requires_a_local_commit_object(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, case: str, message: str
) -> None:
    store, anchor, head, _, _ = promotion_fixture(tmp_path, monkeypatch, case)

    with pytest.raises(MODULE.ProvenanceError, match=message):
        MODULE.verify_main_promotion_lineage(store, anchor, head)


def test_openapi_generator_must_descend_through_exact_squash_source(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    store, anchor, head, squash, foreign = promotion_fixture(
        tmp_path, monkeypatch, "valid-descendant",
    )

    source = MODULE.main_promotion_source(store, anchor, squash, generator=anchor)
    assert source is not None
    assert MODULE.main_promotion_source(store, anchor, head, generator=anchor) == source
    assert MODULE.main_promotion_source(store, anchor, head, generator=foreign) is None


def test_openapi_squash_proof_cannot_use_a_pre_merge_wrapper(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    store, anchor, head, _, _ = promotion_fixture(tmp_path, monkeypatch, "valid")

    assert MODULE.main_promotion_source(store, anchor, head, generator=anchor) is None


def test_historical_rust_count_mutation_is_rejected(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)
    expected = manifest["lineage"]["implementation_origin"]["rust"]

    def wrong_count(_store: Any, commit: str, _prefixes: Any, _cache: Any) -> tuple[int, int]:
        record = next(
            value for value in manifest["lineage"].values() if value["commit"] == commit
        )
        if commit == manifest["lineage"]["implementation_origin"]["commit"]:
            return expected["paths"], expected["lines"] + 1
        return record["rust"]["paths"], record["rust"]["lines"]

    monkeypatch.setattr(MODULE, "historical_rust_count", wrong_count)
    with pytest.raises(MODULE.ProvenanceError, match="observed"):
        MODULE.validate_provenance(tmp_path, manifest, store)


def test_selected_blob_state_mutation_is_rejected(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)
    manifest["selected_paths"][0]["protected_integration"]["blob"] = "f" * 40

    with pytest.raises(MODULE.ProvenanceError, match="state for"):
        MODULE.validate_provenance(tmp_path, manifest, store)


def test_donor_absence_mutation_is_rejected(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)
    selected = next(
        entry
        for entry in manifest["selected_paths"]
        if entry["origin"] == "protected_integration"
    )
    donor = manifest["lineage"]["donor"]["commit"]
    store.entries[(donor, selected["path"])] = MODULE.TreeEntry(
        mode="100644",
        object_type="blob",
        oid="f" * 40,
        path=selected["path"],
    )

    with pytest.raises(MODULE.ProvenanceError, match="unexpectedly contains"):
        MODULE.validate_provenance(tmp_path, manifest, store)


def test_object_format_mutation_is_rejected(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)
    store.format = "sha256"

    with pytest.raises(MODULE.ProvenanceError, match="object format"):
        MODULE.validate_provenance(tmp_path, manifest, store)


@pytest.mark.parametrize("field", ["bytes", "sha256"])
def test_cargo_lock_content_mutations_are_rejected(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, field: str
) -> None:
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)
    lock = manifest["signed_lock_anchor"]["cargo_lock"]
    lock[field] = lock[field] + 1 if field == "bytes" else "0" * 64

    with pytest.raises(MODULE.ProvenanceError, match="Cargo.lock"):
        MODULE.validate_provenance(tmp_path, manifest, store)






@pytest.mark.parametrize("source_lines", [0, 25_000])
def test_lineage_verification_does_not_enforce_candidate_source_size(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, source_lines: int,
) -> None:
    """Retired source caps never constrain authenticated historical lineage."""
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)
    assert not (tmp_path / manifest["historical_source_budget"]["path"]).exists()
    candidate = tmp_path / "candidate.rs"
    candidate.write_text("// candidate source\n" * source_lines, encoding="utf-8")
    result = MODULE.validate_provenance(tmp_path, manifest, store)
    assert result["roles"] == len(manifest["lineage"])


@pytest.mark.parametrize("valid_blob", [True, False])
def test_head_lock_can_change_only_with_verified_blob_identity(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, valid_blob: bool,
) -> None:
    verify_object_id = MODULE.verify_object_id
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)
    store.head_oid = "f" * 40
    updated_bytes = b"fixture blob\n"
    updated_oid = MODULE.git_object_id("blob", updated_bytes)
    if not valid_blob:
        updated_oid = "e" * 40
    store.entries[(store.head_oid, "Cargo.lock")] = MODULE.TreeEntry(
        mode="100644", object_type="blob", oid=updated_oid, path="Cargo.lock",
    )
    verified: list[str] = []

    def verify_candidate(oid: str, kind: str, data: bytes) -> None:
        if oid == updated_oid:
            verified.append(oid)
            verify_object_id(oid, kind, data)

    monkeypatch.setattr(MODULE, "verify_object_id", verify_candidate)
    if not valid_blob:
        with pytest.raises(MODULE.ProvenanceError, match="unexpected id"):
            MODULE.validate_provenance(tmp_path, manifest, store)
        return

    report = MODULE.validate_provenance(tmp_path, manifest, store)
    assert verified == [updated_oid]
    assert report["historical_cargo_lock_bytes"] == len(store.lock_bytes)
    assert report["head_cargo_lock_bytes"] == len(updated_bytes)
    assert report["head_cargo_lock_blob"] == updated_oid
    assert report["head_cargo_lock_sha256"] == hashlib.sha256(updated_bytes).hexdigest()


@pytest.mark.parametrize(
    ("mode", "object_type"),
    [(None, None), ("120000", "blob"), ("100755", "blob"), ("040000", "tree")],
)
def test_head_lock_must_be_a_regular_file(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch,
    mode: str | None, object_type: str | None,
) -> None:
    manifest, store = prepare_valid_fixture(tmp_path, monkeypatch)
    store.head_oid = "f" * 40
    if mode is not None:
        store.entries[(store.head_oid, "Cargo.lock")] = MODULE.TreeEntry(
            mode=mode, object_type=object_type, oid="e" * 40, path="Cargo.lock",
        )

    with pytest.raises(MODULE.ProvenanceError, match="HEAD Cargo.lock must be a regular"):
        MODULE.validate_provenance(tmp_path, manifest, store)
