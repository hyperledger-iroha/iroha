"""Check the test targets invoked by the Nexus jobs without building a network."""

import os
from pathlib import Path
import subprocess
import tomllib


ROOT = Path(__file__).resolve().parents[2]


def test_nexus_launchers_use_registered_integration_targets(tmp_path: Path) -> None:
    """Autodiscovery is disabled, so each launcher must name a Cargo test target."""
    manifest = tomllib.loads((ROOT / "integration_tests/Cargo.toml").read_text())
    targets = {entry["name"] for entry in manifest["test"]}
    cargo = tmp_path / "cargo"
    cargo.write_text('#!/usr/bin/env bash\nprintf "%s\\n" "$@" >> "$CARGO_ARGS"\n')
    cargo.chmod(0o755)
    for launcher in ("cross_dataspace_localnet", "cross_lane_proofs"):
        args_file = tmp_path / launcher
        subprocess.run(
            ["bash", ROOT / f"ci/check_nexus_{launcher}.sh"],
            cwd=ROOT,
            env={
                **os.environ,
                "PATH": f"{tmp_path}{os.pathsep}{os.environ['PATH']}",
                "CARGO_ARGS": str(args_file),
                "IROHA_TEST_NETWORK_PERMIT_DIR": str(tmp_path),
            },
            check=True,
        )
        args = args_file.read_text().splitlines()
        assert args.count("--test") == 1
        assert args[args.index("--test") + 1] in targets
        if launcher == "cross_lane_proofs":
            target = args[args.index("--test") + 1]
            case = args[args.index("--test") + 2]
            module, test = case.split("::")
            sources = ROOT / "integration_tests/tests"
            assert f"mod {module};" in (sources / f"{target}.rs").read_text()
            assert f"fn {test}(" in (sources / f"{module}.rs").read_text()
            assert "--exact" in args
