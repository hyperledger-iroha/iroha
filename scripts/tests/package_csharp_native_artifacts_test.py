#!/usr/bin/env python3
"""Tests for deterministic, fail-closed C# ABI-34 native NuGet packaging."""

from __future__ import annotations

import hashlib
import itertools
import json
import os
import re
import stat
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPTS_DIR = REPO_ROOT / "scripts"
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

import check_native_sdk_artifact as artifact_checker  # noqa: E402
import package_csharp_native_artifacts as packager  # noqa: E402


SOURCE_COMMIT = "a" * 40
CONTRACT_ERRORS = (
    packager.CSharpNativePackageError,
    artifact_checker.ArtifactContractError,
)


def clean_source_state(_root: Path) -> tuple[str, bool]:
    """Return a deterministic clean source state for isolated package tests."""

    return SOURCE_COMMIT, True


def write_inputs(root: Path) -> dict[str, bytes]:
    """Write one exact synthetic five-target evidence inventory."""

    payloads: dict[str, bytes] = {}
    for index, asset in enumerate(packager.NATIVE_ASSETS):
        target_root = root / asset.target
        target_root.mkdir(parents=True)
        payload = f"native-{index}-{asset.target}\n".encode()
        payloads[asset.package_path] = payload
        artifact_path = target_root / asset.library_name
        artifact_path.write_bytes(payload)
        manifest = {
            "artifact_sha256": hashlib.sha256(payload).hexdigest(),
            "artifact_size": len(payload),
            "bridge_abi_version": artifact_checker.REQUIRED_BRIDGE_ABI_VERSION,
            "privacy_c_exports": list(
                artifact_checker.APPROVED_PRIVACY_C_EXPORTS
            ),
            "privacy_c_exports_inspected": True,
            "required_symbols": list(artifact_checker.REQUIRED_SYMBOLS["csharp"]),
            "schema": artifact_checker.SCHEMA,
            "sdk": "csharp",
            "source_commit": SOURCE_COMMIT,
            "source_tree_clean": True,
            "target": asset.target,
            "workspace_source_manifest_sha256": "b" * 64,
        }
        (target_root / packager.EVIDENCE_MANIFEST_NAME).write_bytes(
            artifact_checker.canonical_manifest_bytes(manifest)
        )
    return payloads


def snapshot(root: Path) -> dict[str, bytes]:
    """Return the byte-exact regular-file inventory below a test directory."""

    return {
        path.relative_to(root).as_posix(): path.read_bytes()
        for path in sorted(root.rglob("*"))
        if path.is_file()
    }


def link_directory(link: Path, target: Path) -> None:
    """Use an actual NTFS junction without requiring Windows symlink privilege."""

    if os.name == "nt":
        subprocess.run(
            ["cmd.exe", "/d", "/c", "mklink", "/J", str(link), str(target)],
            cwd=link.parent,
            check=True,
            capture_output=True,
        )
    else:
        link.symlink_to(target, target_is_directory=True)


def write_package(path: Path, payloads: dict[str, bytes], *, extra_runtime: bool = False) -> None:
    """Write a minimal NuGet-shaped ZIP containing the requested native bytes."""

    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("_rels/.rels", b"<Relationships />")
        for package_path, payload in payloads.items():
            archive.writestr(package_path, payload)
        if extra_runtime:
            archive.writestr("runtimes/linux-musl-x64/native/libconnect_norito_bridge.so", b"extra")


class CSharpNativePackageTests(unittest.TestCase):
    """Exercise inventory, provenance, deterministic staging, and package checks."""

    def test_exact_rust_target_to_nuget_rid_mapping(self) -> None:
        self.assertEqual(
            tuple(
                (asset.target, asset.rid, asset.library_name)
                for asset in packager.NATIVE_ASSETS
            ),
            (
                ("x86_64-unknown-linux-gnu", "linux-x64", "libconnect_norito_bridge.so"),
                ("aarch64-unknown-linux-gnu", "linux-arm64", "libconnect_norito_bridge.so"),
                ("x86_64-apple-darwin", "osx-x64", "libconnect_norito_bridge.dylib"),
                ("aarch64-apple-darwin", "osx-arm64", "libconnect_norito_bridge.dylib"),
                ("x86_64-pc-windows-msvc", "win-x64", "connect_norito_bridge.dll"),
            ),
        )

    def test_stage_is_byte_deterministic_and_verifiable(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            inputs = root / "inputs"
            inputs.mkdir()
            write_inputs(inputs)
            first = root / "first"
            second = root / "second"
            first_manifest = packager.stage_package(
                inputs,
                first,
                root,
                source_state=clean_source_state,
            )
            second_manifest = packager.stage_package(
                inputs,
                second,
                root,
                source_state=clean_source_state,
            )
            self.assertEqual(first_manifest, second_manifest)
            self.assertEqual(snapshot(first), snapshot(second))
            self.assertEqual(
                packager.verify_stage(first, root, source_state=clean_source_state),
                first_manifest,
            )

    def test_copy_preserves_crlf_lf_and_binary_data_after_control_z(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            data = b"MZ\x00\r\n\n\x1a\xff\x80\r\n"
            source = root / "bridge.dll"
            source.write_bytes(data)
            destination = root / "new" / "native" / source.name
            packager._copy_authenticated_file(
                source,
                destination,
                expected_sha256=hashlib.sha256(data).hexdigest(),
                expected_size=len(data),
            )
            self.assertEqual(destination.read_bytes(), data)
            manifest = root / "new" / "evidence.json"
            packager._write_fresh(manifest, b"{}\n")
            self.assertEqual(manifest.read_bytes(), b"{}\n")

    def test_windows_copy_requires_stable_ctime_within_each_metadata_channel(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "input.dll"
            source.write_bytes(b"original")
            original = source.lstat()
            digest = hashlib.sha256(b"original").hexdigest()

            def observation(ctime: int) -> SimpleNamespace:
                return SimpleNamespace(
                    st_dev=original.st_dev,
                    st_ino=original.st_ino,
                    st_size=original.st_size,
                    st_mode=original.st_mode,
                    st_mtime_ns=original.st_mtime_ns,
                    st_ctime_ns=ctime,
                    st_nlink=1,
                )

            for changed in ("neither", "descriptor", "path"):
                named = [observation(1), observation(3 if changed == "path" else 1)]
                opened = [observation(2), observation(3 if changed == "descriptor" else 2)]
                destination = root / changed
                with (
                    self.subTest(changed=changed),
                    patch.object(artifact_checker, "_windows_host_semantics", return_value=True),
                    patch.object(packager, "_regular_file_metadata", side_effect=[*named, original]),
                    patch.object(os, "fstat", side_effect=opened),
                    patch.object(artifact_checker, "stable_artifact_identity", return_value=(digest, 8)),
                ):
                    def copy() -> None:
                        packager._copy_authenticated_file(
                            source, destination, expected_sha256=digest, expected_size=8
                        )

                    if changed == "neither":
                        copy()
                        self.assertEqual(destination.read_bytes(), b"original")
                    else:
                        with self.assertRaisesRegex(
                            packager.CSharpNativePackageError, "changed while it was staged"
                        ):
                            copy()

    def test_regular_file_mode_does_not_admit_a_reparse_point(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "package.nupkg"
            path.write_bytes(b"payload")
            original = Path.lstat

            def metadata(candidate: Path) -> os.stat_result:
                if candidate == path:
                    return SimpleNamespace(
                        st_mode=stat.S_IFREG | 0o644,
                        st_file_attributes=stat.FILE_ATTRIBUTE_REPARSE_POINT,
                        st_nlink=1,
                        st_size=7,
                    )
                return original(candidate)

            with patch.object(Path, "lstat", metadata), self.assertRaisesRegex(
                packager.CSharpNativePackageError, "regular file"
            ):
                packager._regular_file_metadata(path, "NuGet")

    def test_input_and_staged_directory_links_are_rejected_before_descent(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            inputs = root / "inputs"
            write_inputs(inputs)
            stage = root / "stage"
            packager.stage_package(inputs, stage, root, source_state=clean_source_state)
            target = inputs / packager.NATIVE_ASSETS[0].target
            target.rename(root / "foreign-input")
            link_directory(target, root / "foreign-input")
            with self.assertRaisesRegex(packager.CSharpNativePackageError, "non-linked"):
                packager.stage_package(
                    inputs, root / "other", root, source_state=clean_source_state
                )
            evidence = stage / "evidence"
            evidence.rename(root / "foreign-evidence")
            link_directory(evidence, root / "foreign-evidence")
            with self.assertRaisesRegex(packager.CSharpNativePackageError, "symlink or reparse"):
                packager.verify_stage(stage, root, source_state=clean_source_state)

    @unittest.skipUnless(os.name == "nt", "Windows junction ancestors")
    def test_windows_junction_ancestors_cannot_redirect_inputs_or_outputs(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            original = root / "original"
            original.mkdir()
            inputs = original / "inputs"
            payloads = write_inputs(inputs)
            stage = original / "stage"
            packager.stage_package(inputs, stage, root, source_state=clean_source_state)
            write_package(original / "valid.nupkg", payloads)
            alias = root / "junction"
            link_directory(alias, original)
            before = snapshot(original)
            asset = packager.NATIVE_ASSETS[0]
            payload = payloads[asset.package_path]
            cases = {
                "source": lambda: packager.verify_stage(
                    stage, alias / "inputs", source_state=clean_source_state
                ),
                "input": lambda: packager.stage_package(
                    alias / "inputs", root / "other", root, source_state=clean_source_state
                ),
                "stage": lambda: packager.verify_stage(
                    alias / "stage", root, source_state=clean_source_state
                ),
                "output": lambda: packager.stage_package(
                    inputs, alias / "nested" / "stage", root, source_state=clean_source_state
                ),
                "copy": lambda: packager._copy_authenticated_file(
                    inputs / asset.target / asset.library_name,
                    alias / "nested" / asset.library_name,
                    expected_sha256=hashlib.sha256(payload).hexdigest(),
                    expected_size=len(payload),
                ),
                "manifest": lambda: packager._write_fresh(alias / "nested" / "file", b"{}\n"),
                "package": lambda: packager.verify_package(
                    alias / "valid.nupkg", stage, root, source_state=clean_source_state
                ),
            }
            for label, operation in cases.items():
                with self.subTest(label=label), self.assertRaisesRegex(
                    packager.CSharpNativePackageError, "non-linked"
                ):
                    operation()
            self.assertEqual(snapshot(original), before)
            self.assertFalse((original / "nested").exists())

    def test_matching_zip_bytes_cannot_disguise_native_reparse_entries(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            inputs = root / "inputs"
            payloads = write_inputs(inputs)
            stage = root / "stage"
            packager.stage_package(inputs, stage, root, source_state=clean_source_state)
            package = root / "linked.nupkg"
            for attribute in (stat.FILE_ATTRIBUTE_REPARSE_POINT, stat.S_IFLNK << 16):
                with self.subTest(attribute=attribute):
                    with zipfile.ZipFile(package, "w") as archive:
                        for name, payload in payloads.items():
                            entry = zipfile.ZipInfo(name)
                            if name.endswith(".dll"):
                                entry.external_attr = attribute
                            archive.writestr(entry, payload)
                    with self.assertRaisesRegex(
                        packager.CSharpNativePackageError, "regular unencrypted"
                    ):
                        packager.verify_package(
                            package, stage, root, source_state=clean_source_state
                        )

    def test_missing_extra_and_stale_inputs_fail_closed(self) -> None:
        for mutation in ("missing", "extra", "stale"):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                inputs = root / "inputs"
                inputs.mkdir()
                write_inputs(inputs)
                first_asset = packager.NATIVE_ASSETS[0]
                if mutation == "missing":
                    (
                        inputs
                        / first_asset.target
                        / packager.EVIDENCE_MANIFEST_NAME
                    ).unlink()
                elif mutation == "extra":
                    (inputs / "unreviewed-target").mkdir()
                else:
                    (
                        inputs
                        / first_asset.target
                        / first_asset.library_name
                    ).write_bytes(b"stale replacement")
                with self.assertRaises(CONTRACT_ERRORS):
                    packager.stage_package(
                        inputs,
                        root / "stage",
                        root,
                        source_state=clean_source_state,
                    )

    def test_wrong_abi_and_stale_commit_fail_closed(self) -> None:
        for field, value in (
            ("bridge_abi_version", 20),
            ("source_commit", "b" * 40),
        ):
            with self.subTest(field=field), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                inputs = root / "inputs"
                inputs.mkdir()
                write_inputs(inputs)
                asset = packager.NATIVE_ASSETS[0]
                manifest_path = inputs / asset.target / packager.EVIDENCE_MANIFEST_NAME
                manifest = json.loads(manifest_path.read_text(encoding="ascii"))
                manifest[field] = value
                manifest_path.write_text(
                    json.dumps(manifest, sort_keys=True, separators=(",", ":")) + "\n",
                    encoding="ascii",
                )
                with self.assertRaises(CONTRACT_ERRORS):
                    packager.stage_package(
                        inputs,
                        root / "stage",
                        root,
                        source_state=clean_source_state,
                    )

    def test_stage_rejects_extra_or_substituted_files(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            inputs = root / "inputs"
            inputs.mkdir()
            write_inputs(inputs)
            stage = root / "stage"
            packager.stage_package(inputs, stage, root, source_state=clean_source_state)
            (stage / "extra.bin").write_bytes(b"extra")
            with self.assertRaises(CONTRACT_ERRORS):
                packager.verify_stage(stage, root, source_state=clean_source_state)

    def test_package_requires_exact_runtime_inventory_and_bytes(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            inputs = root / "inputs"
            inputs.mkdir()
            payloads = write_inputs(inputs)
            stage = root / "stage"
            packager.stage_package(inputs, stage, root, source_state=clean_source_state)

            valid_package = root / "valid.nupkg"
            write_package(valid_package, payloads)
            packager.verify_package(
                valid_package,
                stage,
                root,
                source_state=clean_source_state,
            )

            extra_package = root / "extra.nupkg"
            write_package(extra_package, payloads, extra_runtime=True)
            with self.assertRaises(CONTRACT_ERRORS):
                packager.verify_package(
                    extra_package,
                    stage,
                    root,
                    source_state=clean_source_state,
                )

            stale_payloads = dict(payloads)
            stale_payloads[packager.NATIVE_ASSETS[0].package_path] = b"replacement"
            stale_package = root / "stale.nupkg"
            write_package(stale_package, stale_payloads)
            with self.assertRaises(CONTRACT_ERRORS):
                packager.verify_package(
                    stale_package,
                    stage,
                    root,
                    source_state=clean_source_state,
                )

    def test_native_smokes_require_pack_success_without_optional_retry_success(self) -> None:
        """Evaluate the smoke condition after optional retry ancestors are skipped."""

        workflow = (REPO_ROOT / ".github/workflows/pr_csharp.yml").read_text()
        smoke = workflow.split("  native-package-smoke:\n", 1)[1]
        header = smoke.split("    strategy:\n", 1)[0]
        self.assertIn("    needs: build-test-pack\n", header)
        match = re.search(r"(?m)^    if: \$\{\{ (.+) \}\}$", header)
        self.assertIsNotNone(match, "optional ancestor skips must not suppress native smokes")
        for cancelled, packed, retry, retry_2 in itertools.product(
            (False, True), ("success", "failure", "skipped", "cancelled", ""),
            ("success", "skipped", "failure"), ("success", "skipped", "failure"),
        ):
            with self.subTest(cancelled=cancelled, packed=packed, retry=retry, retry_2=retry_2):
                prior_success = not cancelled and all(
                    outcome == "success" for outcome in (packed, retry, retry_2)
                )
                expression = match[1].replace("needs.build-test-pack.result", repr(packed))
                functions = {"cancelled()": cancelled, "success()": prior_success,
                             "failure()": "failure" in (packed, retry, retry_2), "always()": True}
                has_status_function = any(name in expression for name in functions)
                for name, value in functions.items():
                    expression = expression.replace(name, repr(value))
                expression = re.sub(r"!(?!=)", "not ", expression).replace("&&", "and").replace("||", "or")
                selected = eval(expression, {"__builtins__": {}}, {})
                if not has_status_function:
                    selected = selected and prior_success
                self.assertEqual(selected, not cancelled and packed == "success")
        self.assertNotIn("continue-on-error:", smoke)
        self.assertIn("      fail-fast: false\n", smoke)
        self.assertEqual(smoke.count("          - os:"), 5)
        self.assertIn("          name: csharp-sdk-native-package-${{ github.sha }}\n", smoke)
        self.assertIn("          path: ${{ runner.temp }}/csharp-sdk-package\n", smoke)
        self.assertIn("          CSHARP_SDK_PACKAGE_CONSUMER_RUNTIME_IDENTIFIER: ${{ matrix.rid }}\n", smoke)
        self.assertIn("        run: ci/check_csharp_sdk_package_consumer.sh\n", smoke)

    def test_repository_pack_and_workflow_contract(self) -> None:
        workflow = (REPO_ROOT / ".github/workflows/pr_csharp.yml").read_text(
            encoding="utf-8"
        )
        project = (
            REPO_ROOT
            / "csharp/src/Hyperledger.Iroha.Sdk/Hyperledger.Iroha.Sdk.csproj"
        ).read_text(encoding="utf-8-sig")
        consumer = (
            REPO_ROOT / "ci/check_csharp_sdk_package_consumer.sh"
        ).read_text(encoding="utf-8")

        reviewed_rows = (
            (
                "ubuntu-24.04",
                "x86_64-unknown-linux-gnu",
                "linux-x64",
                "libconnect_norito_bridge.so",
            ),
            (
                "ubuntu-24.04-arm",
                "aarch64-unknown-linux-gnu",
                "linux-arm64",
                "libconnect_norito_bridge.so",
            ),
            (
                "macos-15-intel",
                "x86_64-apple-darwin",
                "osx-x64",
                "libconnect_norito_bridge.dylib",
            ),
            (
                "macos-15",
                "aarch64-apple-darwin",
                "osx-arm64",
                "libconnect_norito_bridge.dylib",
            ),
            (
                "windows-latest",
                "x86_64-pc-windows-msvc",
                "win-x64",
                "connect_norito_bridge.dll",
            ),
        )
        native_job = workflow[
            workflow.index("  native-release-artifacts:")
            : workflow.index("  native-release-artifact-linux-arm-cross:")
        ]
        arm_cross_job = workflow[
            workflow.index("  native-release-artifact-linux-arm-cross:")
            : workflow.index("  native-release-artifact-linux-arm:")
        ]
        arm_primary_job = workflow[
            workflow.index("  native-release-artifact-linux-arm:")
            : workflow.index("  native-release-artifact-linux-arm-retry:")
        ]
        arm_retry_job = workflow[
            workflow.index("  native-release-artifact-linux-arm-retry:")
            : workflow.index("  native-release-artifact-linux-arm-retry-2:")
        ]
        arm_retry_2_job = workflow[
            workflow.index("  native-release-artifact-linux-arm-retry-2:")
            : workflow.index("  build-test-pack:")
        ]
        build_job = workflow[
            workflow.index("  build-test-pack:")
            : workflow.index("  native-package-smoke:")
        ]
        smoke_job = workflow[workflow.index("  native-package-smoke:") :]
        self.assertIn(
            'env:\n'
            '  # Keep checkout bytes independent of the Windows runner\'s system Git policy.\n'
            '  GIT_CONFIG_COUNT: "1"\n'
            '  GIT_CONFIG_KEY_0: core.autocrlf\n'
            '  GIT_CONFIG_VALUE_0: "false"\n\n'
            'jobs:\n',
            workflow,
        )
        # Both Windows jobs need the same Git settings before checkout and
        # through artifact verification. Unix keeps the native link checkout.
        producer_env = native_job.split("    steps:\n", 1)[0]
        self.assertIn("    env: &native-package-git\n", producer_env)
        self.assertIn("matrix.os == 'windows-latest' && '1.99.1-x86_64-pc-windows-msvc'", native_job)
        self.assertIn(
            "      GIT_CONFIG_COUNT: ${{ matrix.os == 'windows-latest' && '3' || '1' }}\n"
            "      GIT_CONFIG_KEY_1: core.symlinks\n"
            '      GIT_CONFIG_VALUE_1: "false"\n'
            "      GIT_CONFIG_KEY_2: core.longpaths\n"
            '      GIT_CONFIG_VALUE_2: "true"\n',
            producer_env,
        )
        self.assertIn("    env: *native-package-git\n", smoke_job.split("    steps:\n", 1)[0])
        self.assertLess(
            native_job.index("--native-artifact-manifest"),
            native_job.index("cargo build --locked --release -p connect_norito_bridge"),
        )
        for runner, target, rid, library_name in reviewed_rows:
            row = (
                f"          - os: {runner}\n"
                f"            target: {target}\n"
                f"            rid: {rid}\n"
                f"            library_name: {library_name}"
            )
            if target == "aarch64-unknown-linux-gnu":
                self.assertNotIn(row, native_job)
            else:
                self.assertIn(row, native_job)
            self.assertIn(row, smoke_job)
            self.assertIn(f"runtimes/{rid}/native/{library_name}", project)

        self.assertNotIn("ubuntu-24.04-arm", native_job)
        self.assertNotIn("aarch64-unknown-linux-gnu", native_job)
        self.assertEqual(native_job.count("check_native_sdk_artifact.py"), 2)
        self.assertIn("--sdk csharp", native_job)
        self.assertIn('if [[ "$host_target" != "$target" ]]', native_job)
        self.assertIn('if [[ -e target ]]', native_job)
        self.assertIn('cp "target/$target/release/$library_name" "$artifact"', native_job)
        self.assertEqual(
            native_job.count(
                "actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9"
            ),
            2,
        )
        self.assertEqual(
            native_job.count("name: csharp-native-${{ matrix.target }}"), 2
        )
        self.assertEqual(native_job.count("continue-on-error: true"), 1)
        self.assertIn(
            "id: upload_primary\n        continue-on-error: true\n"
            "        uses: actions/upload-artifact@",
            native_job,
        )
        self.assertIn(
            "if: steps.upload_primary.outcome == 'failure'\n"
            "        uses: actions/upload-artifact@",
            native_job,
        )
        self.assertEqual(native_job.count("overwrite: true"), 1)

        self.assertIn("runs-on: ubuntu-24.04", arm_cross_job)
        self.assertNotIn("runs-on: ubuntu-24.04-arm", arm_cross_job)
        self.assertIn(
            "CC_aarch64_unknown_linux_gnu: aarch64-linux-gnu-gcc",
            arm_cross_job,
        )
        self.assertIn(
            "CXX_aarch64_unknown_linux_gnu: aarch64-linux-gnu-g++",
            arm_cross_job,
        )
        self.assertIn(
            "AR_aarch64_unknown_linux_gnu: aarch64-linux-gnu-ar",
            arm_cross_job,
        )
        self.assertIn(
            "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER: "
            "aarch64-linux-gnu-gcc",
            arm_cross_job,
        )
        for package in (
            "binutils-aarch64-linux-gnu",
            "gcc-aarch64-linux-gnu",
            "g++-aarch64-linux-gnu",
            "libc6-dev-arm64-cross",
        ):
            self.assertIn(package, arm_cross_job)
        self.assertIn("target: aarch64-unknown-linux-gnu", arm_cross_job)
        self.assertIn('target="aarch64-unknown-linux-gnu"', arm_cross_job)
        self.assertIn(
            'if [[ "$host_target" != "x86_64-unknown-linux-gnu" ]]',
            arm_cross_job,
        )
        self.assertIn('if [[ -e target ]]', arm_cross_job)
        self.assertNotIn("CARGO_BUILD_JOBS", arm_cross_job)
        self.assertIn(
            "cargo rustc --locked --release -p connect_norito_bridge "
            '\\\n            --target "$target" --lib --crate-type cdylib',
            arm_cross_job,
        )
        self.assertNotIn(
            "cargo build --locked --release -p connect_norito_bridge",
            arm_cross_job,
        )
        self.assertIn(
            "python -I scripts/csharp_linux_arm_cross_handoff.py seal",
            arm_cross_job,
        )
        self.assertIn(
            "python -I scripts/tests/csharp_linux_arm_cross_handoff_test.py",
            arm_cross_job,
        )
        self.assertIn(
            "name: csharp-linux-arm-cross-candidate-${{ github.sha }}",
            arm_cross_job,
        )
        self.assertEqual(
            arm_cross_job.count(
                "name: csharp-linux-arm-cross-candidate-${{ github.sha }}"
            ),
            2,
        )
        self.assertNotIn("name: csharp-native-", arm_cross_job)
        self.assertIn(
            "path: ${{ runner.temp }}/csharp-linux-arm-cross-candidate",
            arm_cross_job,
        )
        self.assertEqual(arm_cross_job.count("retention-days: 14"), 2)
        self.assertIn("compression-level: 0", arm_cross_job)
        self.assertEqual(arm_cross_job.count("continue-on-error: true"), 1)
        self.assertIn(
            "id: upload_primary\n        continue-on-error: true\n"
            "        uses: actions/upload-artifact@",
            arm_cross_job,
        )
        self.assertIn(
            "if: steps.upload_primary.outcome == 'failure'\n"
            "        uses: actions/upload-artifact@",
            arm_cross_job,
        )
        self.assertEqual(arm_cross_job.count("overwrite: true"), 1)
        for action in (
            "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1",
            "actions/setup-python@6d4fd22b20465ccc0f7354476588e8df7c9ca0e0",
            "actions-rust-lang/setup-rust-toolchain@ecabd13d1c56bd1345c230e542e9144811ad706f",
        ):
            self.assertEqual(arm_cross_job.count(action), 1)
        self.assertEqual(
            arm_cross_job.count(
                "actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9"
            ),
            2,
        )

        for arm_job in (arm_primary_job, arm_retry_job, arm_retry_2_job):
            self.assertIn("runs-on: ubuntu-24.04-arm", arm_job)
            self.assertIn("timeout-minutes: 20", arm_job)
            self.assertIn('target="aarch64-unknown-linux-gnu"', arm_job)
            self.assertIn('library_name="libconnect_norito_bridge.so"', arm_job)
            self.assertIn('machine="$(uname -m)"', arm_job)
            self.assertIn('if [[ "$machine" != "aarch64" ]]', arm_job)
            self.assertNotIn("CARGO_BUILD_JOBS", arm_job)
            self.assertNotIn("cargo rustc", arm_job)
            self.assertNotIn("cargo build", arm_job)
            self.assertIn(
                "name: csharp-linux-arm-cross-candidate-${{ github.sha }}",
                arm_job,
            )
            self.assertIn(
                "path: ${{ runner.temp }}/csharp-linux-arm-cross-candidate",
                arm_job,
            )
            self.assertIn(
                "python -I scripts/csharp_linux_arm_cross_handoff.py verify-stage",
                arm_job,
            )
            self.assertIn('--stage-artifact "$artifact"', arm_job)
            self.assertIn('--artifact "$artifact"', arm_job)
            self.assertNotIn(
                '--artifact "$candidate_root/$library_name"', arm_job
            )
            self.assertNotIn(
                'cp "target/$target/release/$library_name" "$artifact"', arm_job
            )
            self.assertEqual(arm_job.count("check_native_sdk_artifact.py"), 2)
            self.assertIn("--sdk csharp", arm_job)
            self.assertEqual(
                arm_job.count("name: csharp-native-aarch64-unknown-linux-gnu"), 2
            )
            self.assertIn("path: ${{ runner.temp }}/csharp-native-upload", arm_job)
            self.assertIn("if-no-files-found: error", arm_job)
            self.assertIn("retention-days: 14", arm_job)
            self.assertIn("compression-level: 0", arm_job)
            self.assertIn(
                "id: upload_primary\n        continue-on-error: true\n"
                "        uses: actions/upload-artifact@",
                arm_job,
            )
            self.assertIn(
                "id: upload_retry\n"
                "        if: steps.upload_primary.outcome == 'failure'\n"
                "        uses: actions/upload-artifact@",
                arm_job,
            )
            self.assertEqual(
                arm_job.count(
                    "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1"
                ),
                1,
            )
            self.assertEqual(
                arm_job.count(
                    "actions/setup-python@6d4fd22b20465ccc0f7354476588e8df7c9ca0e0"
                ),
                1,
            )
            self.assertEqual(
                arm_job.count(
                    "actions-rust-lang/setup-rust-toolchain@ecabd13d1c56bd1345c230e542e9144811ad706f"
                ),
                0,
            )
            self.assertEqual(
                arm_job.count(
                    "actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333"
                ),
                1,
            )
            self.assertEqual(
                arm_job.count(
                    "actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9"
                ),
                2,
            )

        self.assertNotIn("CARGO_BUILD_JOBS", workflow)
        self.assertEqual(workflow.count("continue-on-error: true"), 7)
        self.assertEqual(
            workflow.count(
                "artifact_id: ${{ steps.upload_primary.outcome == 'success' && "
                "steps.upload_primary.outputs.artifact-id || "
                "steps.upload_retry.outputs.artifact-id }}"
            ),
            2,
        )
        self.assertIn(
            '      - "scripts/csharp_linux_arm_cross_handoff.py"', workflow
        )
        self.assertIn(
            '      - "scripts/tests/csharp_linux_arm_cross_handoff_test.py"',
            workflow,
        )
        self.assertIn(
            "needs: native-release-artifact-linux-arm-cross", arm_primary_job
        )
        self.assertIn("continue-on-error: true", arm_primary_job)
        self.assertIn(
            "artifact_id: ${{ steps.upload_primary.outcome == 'success' && "
            "steps.upload_primary.outputs.artifact-id || "
            "steps.upload_retry.outputs.artifact-id }}",
            arm_primary_job,
        )
        self.assertIn("        id: upload_primary\n", arm_primary_job)
        self.assertIn("        id: upload_retry\n", arm_primary_job)
        self.assertEqual(arm_primary_job.count("overwrite: true"), 1)
        self.assertIn(
            "      - native-release-artifact-linux-arm-cross", arm_retry_job
        )
        self.assertIn("      - native-release-artifact-linux-arm", arm_retry_job)
        self.assertIn("!cancelled()", arm_retry_job)
        self.assertIn(
            "needs.native-release-artifact-linux-arm-cross.result == 'success'",
            arm_retry_job,
        )
        self.assertIn(
            "needs.native-release-artifact-linux-arm.outputs.artifact_id == ''",
            arm_retry_job,
        )
        self.assertIn("continue-on-error: true", arm_retry_job)
        self.assertIn(
            "artifact_id: ${{ steps.upload_primary.outcome == 'success' && "
            "steps.upload_primary.outputs.artifact-id || "
            "steps.upload_retry.outputs.artifact-id }}",
            arm_retry_job,
        )
        self.assertIn("        id: upload_primary\n", arm_retry_job)
        self.assertIn("        id: upload_retry\n", arm_retry_job)
        self.assertEqual(arm_retry_job.count("overwrite: true"), 2)

        self.assertIn(
            "      - native-release-artifact-linux-arm-cross", arm_retry_2_job
        )
        self.assertIn("      - native-release-artifact-linux-arm", arm_retry_2_job)
        self.assertIn(
            "      - native-release-artifact-linux-arm-retry", arm_retry_2_job
        )
        self.assertIn("!cancelled()", arm_retry_2_job)
        self.assertIn(
            "needs.native-release-artifact-linux-arm-cross.result == 'success'",
            arm_retry_2_job,
        )
        self.assertIn(
            "needs.native-release-artifact-linux-arm.outputs.artifact_id == ''",
            arm_retry_2_job,
        )
        self.assertIn(
            "needs.native-release-artifact-linux-arm-retry.outputs.artifact_id == ''",
            arm_retry_2_job,
        )
        self.assertNotIn("\n    continue-on-error: true\n", arm_retry_2_job)
        self.assertNotIn("    outputs:\n", arm_retry_2_job)
        self.assertIn("        id: upload_primary\n", arm_retry_2_job)
        self.assertIn("        id: upload_retry\n", arm_retry_2_job)
        self.assertEqual(arm_retry_2_job.count("overwrite: true"), 2)
        self.assertNotIn("csharp-native-aarch64-unknown-linux-gnu-retry", workflow)

        self.assertIn("      - native-release-artifacts", build_job)
        self.assertIn("      - native-release-artifact-linux-arm-cross", build_job)
        self.assertIn("      - native-release-artifact-linux-arm", build_job)
        self.assertIn("      - native-release-artifact-linux-arm-retry", build_job)
        self.assertIn("      - native-release-artifact-linux-arm-retry-2", build_job)
        self.assertIn("!cancelled()", build_job)
        self.assertIn(
            "needs.native-release-artifacts.result == 'success'", build_job
        )
        self.assertIn(
            "needs.native-release-artifact-linux-arm-cross.result == 'success'",
            build_job,
        )
        self.assertIn(
            "needs.native-release-artifact-linux-arm.outputs.artifact_id != ''",
            build_job,
        )
        self.assertIn(
            "needs.native-release-artifact-linux-arm-retry.outputs.artifact_id != ''",
            build_job,
        )
        self.assertIn(
            "needs.native-release-artifact-linux-arm-retry-2.result == 'success'",
            build_job,
        )
        self.assertIn("pattern: csharp-native-*", build_job)
        self.assertIn("merge-multiple: true", build_job)
        self.assertIn("package_csharp_native_artifacts.py stage", build_job)
        replay = "dotnet run --file tests/ReleaseReproducibility.cs --disable-build-servers"
        self.assertLess(build_job.index(replay), build_job.index("dotnet pack "))
        self.assertIn(replay + "\n          if ($LASTEXITCODE -ne 0)", smoke_job)
        self.assertIn("package_csharp_native_artifacts.py verify-package", build_job)
        self.assertIn(
            "python3 -I scripts/tests/package_csharp_native_artifacts_test.py",
            build_job,
        )
        self.assertIn("BeforeTargets=\"GenerateNuspec\"", project)
        self.assertIn("$(IrohaNativePackageScript)&quot; verify-stage", project)
        self.assertIn("SoraFsReferenceValidators.IsAppealFinanceAvailable()", consumer)
        self.assertIn("NativeLibrary.Load(", consumer)
        self.assertIn("typeof(SoraFsReferenceValidators).Assembly", consumer)
        self.assertIn("NativeLibrary.GetExport(feeBridge, symbol)", consumer)
        self.assertIn("NativeLibrary.TryGetExport(feeBridge, retired, out _)", consumer)
        self.assertIn("NativeLibrary.Free(feeBridge)", consumer)
        for symbol in (
            "connect_norito_retail_fee_intent_hash_v1",
            "connect_norito_retail_fee_assessment_marker_v1",
            "connect_norito_retail_fee_assessment_decode_v1",
        ):
            self.assertIn(symbol, consumer)
        self.assertNotIn("ValidationFeeHijiriQuoteNative.", consumer)
        self.assertIn("CSHARP_SDK_PACKAGE_CONSUMER_RUNTIME_IDENTIFIER", consumer)


if __name__ == "__main__":
    unittest.main()
