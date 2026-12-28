"""Check the Apple linker arguments emitted by the Core and Torii build scripts."""

import os
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
OPTION = "-no_warn_eh_frame_too_large"


@pytest.fixture(scope="module", params=["iroha_core", "iroha_torii"])
def build_script(request, tmp_path_factory):
    directory = tmp_path_factory.mktemp(request.param)
    executable = directory / "build-script"
    source = ROOT / "crates" / request.param / "build.rs"
    subprocess.run(
        ["rustc", "--edition=2024", "-Dwarnings", str(source), "-o", str(executable)],
        check=True,
    )
    return executable


@pytest.mark.skipif(os.name != "posix", reason="uses a POSIX xcrun fixture")
@pytest.mark.parametrize(
    "overrides,probe,emit",
    [
        ({}, True, True),
        ({"PROFILE": "release"}, False, False),
        ({"OPT_LEVEL": "1"}, False, False),
        ({"CARGO_CFG_TARGET_OS": "linux"}, False, False),
        ({"TARGET": "x86_64-apple-darwin"}, False, False),
        ({"RUSTC_LINKER": "custom"}, False, False),
        ({"UNSUPPORTED": "1"}, True, False),
    ],
)
def test_only_supported_native_debug_links_use_the_option(
    tmp_path, build_script, overrides, probe, emit
):
    xcrun = tmp_path / "xcrun"
    xcrun.write_text(
        '#!/bin/sh\nprintf "%s" "$*" > probe\nexit "${UNSUPPORTED:-0}"\n',
        encoding="utf-8",
    )
    xcrun.chmod(0o700)
    result = subprocess.run(
        [build_script],
        cwd=tmp_path,
        env={
            "PATH": str(tmp_path),
            "HOST": "aarch64-apple-darwin",
            "TARGET": "aarch64-apple-darwin",
            "CARGO_CFG_TARGET_OS": "macos",
            "PROFILE": "debug",
            "OPT_LEVEL": "0",
            **overrides,
        },
        capture_output=True,
        text=True,
        check=True,
    )
    record = tmp_path / "probe"
    assert record.exists() == probe
    if probe:
        assert record.read_text(encoding="utf-8") == f"ld -v {OPTION}"
    args = [line for line in result.stdout.splitlines() if "rustc-link-arg" in line]
    assert args == ([f"cargo:rustc-link-arg=-Wl,{OPTION}"] if emit else [])
