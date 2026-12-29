"""CI image identity must be checked before any dependent container starts."""

from pathlib import Path
import os
import re
import subprocess
import tomllib

import pytest


ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / ".github/workflows"
IMAGE = "image: ${{ needs.ci_image.outputs.image }}"
COUNTS = {
    "nightly_sumeragi.yml": 12,
    "nightly_sumeragi_soak.yml": 2,
    "openapi.yml": 2,
    "pr.yml": 13,
    "pr_python_static.yml": 1,
    "publish.yml": 1,
    "publish_custom.yml": 1,
    "publish_dev.yml": 1,
    "workspace_release.yml": 6,
}


def jobs(source: str) -> dict[str, str]:
    """Extract top-level job blocks without interpreting shell expressions."""
    body = source.split("\njobs:\n", 1)[1]
    return {
        block.split(":", 1)[0].strip(): block
        for block in re.split(r"(?=^  [\w-]+:\n)", body, flags=re.M)
        if re.match(r"^  [\w-]+:\n", block)
    }


def violations(source: str) -> list[str]:
    """Reject a selected CI container without its validated-output dependency."""
    errors = []
    blocks = jobs(source)
    if "uses: ./.github/workflows/ci_image_preflight.yml" not in blocks.get("ci_image", ""):
        errors.append("missing hosted preflight")
    for name, block in blocks.items():
        if IMAGE not in block:
            continue
        needs = re.findall(r"^    needs: (.+)$", block, flags=re.M)
        if len(needs) != 1 or "ci_image" not in [item.strip() for item in needs[0].strip("[]").split(",")]:
            errors.append(f"{name} is not gated by preflight")
    return errors


@pytest.mark.parametrize("name,count", COUNTS.items())
def test_all_ci_consumers_are_gated(name: str, count: int) -> None:
    source = (WORKFLOWS / name).read_text()
    assert source.count(IMAGE) == count
    assert violations(source) == []
    # An output expression alone cannot substitute for the dependency edge.
    for job, block in jobs(source).items():
        if IMAGE in block:
            changed = re.sub(r"^    needs: .+\n", "", block, flags=re.M)
            assert f"{job} is not gated by preflight" in violations(source.replace(block, changed))


@pytest.mark.parametrize("status", [0, 37])
def test_hosted_openapi_replays_prime_locked_cargo_before_offline_builds(
    tmp_path: Path, status: int,
) -> None:
    """A fresh hosted runner must stop before replay if dependency provisioning fails."""
    blocks = jobs((WORKFLOWS / "openapi.yml").read_text())
    canonical = blocks["canonical-spec"]
    android = blocks["android-codegen"]
    for body in (canonical, android):
        assert "runs-on: ubuntu-24.04" in body
        assert IMAGE in body
    assert "needs: [canonical-spec, ci_image]" in android
    assert "persist-credentials: false" in canonical
    for body, anchor in ((canonical, "&"), (android, "*")):
        order = [body.index(anchor + step) for step in (
            "replay_mounts", "replay_checkout", "replay_node", "replay_lock",
            "replay_dependencies", "replay_clean",
        )]
        assert order == sorted(order)
    block = canonical.split("      - &replay_dependencies\n", 1)[1].split("\n      - ", 1)[0]
    command = "\n".join(line[10:] for line in block.split("        run: |\n", 1)[1].splitlines())
    channel = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    cargo = tmp_path / "pinned cargo"
    for tool, script in (
        (tmp_path / "rustup", f'test "$*" = "which --toolchain {channel} cargo"\necho "$PINNED"'),
        (cargo, 'test "$*" = "fetch --locked"\nexit "$STATUS"'),
    ):
        tool.write_text(f"#!/bin/sh\nset -eu\n{script}\n")
        tool.chmod(0o700)
    output = tmp_path / "github-env"
    result = subprocess.run(
        ["bash", "-c", command], cwd=ROOT,
        env={**os.environ, "PATH": f"{tmp_path}:{os.environ['PATH']}", "PINNED": str(cargo),
             "STATUS": str(status), "GITHUB_ENV": str(output)},
        capture_output=True, text=True, check=False,
    )
    assert result.returncode == status, result.stderr
    if status:
        assert not output.exists()
    else:
        assert output.read_text() == f"IROHA_RELEASE_CARGO_BIN={cargo.resolve()}\n"


def test_no_workflow_starts_from_an_unchecked_ci_variable_or_old_tag() -> None:
    for path in WORKFLOWS.glob("*.yml"):
        source = path.read_text()
        assert "image: ${{ vars.IROHA_CI_IMAGE }}" not in source, path
        assert "hyperledger/iroha2-ci:nightly-2025-05-08" not in source, path


@pytest.mark.parametrize("reference,valid", [
    ("registry.example/ci@sha256:" + "a" * 64, True),
    ("", False),
    ("registry.example/ci:latest", False),
    ("registry.example/ci@sha256:" + "A" * 64, False),
    ("registry.example/ci@sha256:" + "a" * 64 + "\nimage=evil", False),
    ("registry.example/ci;echo injected", False),
])
def test_preflight_emits_only_a_validated_digest(tmp_path: Path, reference: str, valid: bool) -> None:
    source = (WORKFLOWS / "ci_image_preflight.yml").read_text()
    assert "runs-on: ubuntu-latest" in source
    assert "container:" not in source
    assert "shell: bash" in source
    assert "value: ${{ jobs.validate.outputs.image }}" in source
    assert "image: ${{ steps.validate.outputs.image }}" in source
    command = "\n".join(line[10:] for line in source.split("        run: |\n", 1)[1].splitlines())
    output = tmp_path / "github-output"
    result = subprocess.run(
        ["bash", "-eo", "pipefail", "-c", command], cwd=ROOT,
        env={**os.environ, "IROHA_CI_IMAGE": reference, "GITHUB_OUTPUT": str(output)},
        capture_output=True, text=True, check=False,
    )
    if valid:
        assert result.returncode == 0, result.stderr
        assert output.read_text() == f"image={reference}\n"
    else:
        assert result.returncode != 0
        assert not output.exists()


def test_image_recipe_uses_current_pinned_tools_without_a_remote_installer() -> None:
    source = (ROOT / "Dockerfile.build").read_text()
    toolchain = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    assert f"RUSTUP_TOOLCHAIN={toolchain}" in source
    assert "--toolchain stable" not in source
    assert "cargo install grcov" not in source
    assert "install.python-poetry.org" not in source
    assert "releases/download/v0.10.8/" in source
    assert "sha256sum --check --strict" in source
    assert "--only-binary=:all: --require-hashes -r /tmp/ci_image_poetry.lock" in source
    assert "sys.version_info[:2] == (3, 14)" in source
    poetry_lock = (ROOT / "scripts/ci_image_poetry.lock").read_text()
    assert "poetry==2.5.1" in poetry_lock
    assert "--python-platform linux" in poetry_lock
    assert "httpx2-jsfetch" not in poetry_lock
    assert "emscripten" not in poetry_lock
    publish = (WORKFLOWS / "ci_image.yml").read_text()
    assert "tags: hyperledger/iroha2-ci:sha-${{ github.sha }}" in publish
    assert "provenance: mode=max" in publish
    assert "sbom: true" in publish
    assert "${{ steps.build.outputs.digest }}" in publish


def candidate_qualification_violations(source: str) -> list[str]:
    """Require scan and native checks to consume the validated build identity."""
    blocks = jobs(source)
    errors = []
    build = blocks.get("dockerhub", "")
    if "image: ${{ steps.candidate.outputs.image }}" not in build:
        errors.append("missing validated build output")
    for name in ("image_scan", "linux_components"):
        block = blocks.get(name, "")
        if ("needs: dockerhub" not in block
                or "image: ${{ needs.dockerhub.outputs.image }}" not in block
                or "continue-on-error:" in block):
            errors.append(name + " lost mandatory candidate custody")
    scan = blocks.get("image_scan", "")
    if "fail-build: true" not in scan or "severity-cutoff: high" not in scan:
        errors.append("vulnerability refusal weakened")
    return errors


def test_candidate_image_checks_cannot_substitute_identity_or_ignore_refusal() -> None:
    source = (WORKFLOWS / "ci_image.yml").read_text()
    assert candidate_qualification_violations(source) == []
    for before, after in (
        ("image: ${{ steps.candidate.outputs.image }}", "image: mutable:latest"),
        ("needs: dockerhub", "needs: unrelated"),
        ("image: ${{ needs.dockerhub.outputs.image }}", "image: mutable:latest"),
        ("fail-build: true", "fail-build: false"),
        ("severity-cutoff: high", "severity-cutoff: critical"),
        ("  linux_components:\n", "  linux_components:\n    continue-on-error: true\n"),
    ):
        assert before in source
        assert candidate_qualification_violations(source.replace(before, after))


@pytest.mark.parametrize("uid,gid,valid", [(1001, 1001, True), (0, 1001, False), (1001, 0, False)])
def test_candidate_builder_uses_the_unprivileged_runner_identity(
    tmp_path: Path, uid: int, gid: int, valid: bool,
) -> None:
    source = (WORKFLOWS / "ci_image.yml").read_text()
    assert '"BUILDER_UID=${{ steps.builder_identity.outputs.uid }}"' in source
    assert '"BUILDER_GID=${{ steps.builder_identity.outputs.gid }}"' in source
    assert 'test "$(id -u)" -gt 0' in jobs(source)["linux_components"]
    step = source.split("        id: builder_identity\n", 1)[1].split("      - name:", 1)[0]
    command = "\n".join(line[10:] for line in step.split("        run: |\n", 1)[1].splitlines())
    fake_id = tmp_path / "id"
    fake_id.write_text(f'#!/bin/sh\ncase "$1" in -u) echo {uid};; -g) echo {gid};; *) exit 2;; esac\n')
    fake_id.chmod(0o755)
    output = tmp_path / "output"
    result = subprocess.run(
        ["bash", "-eo", "pipefail", "-c", command],
        env={**os.environ, "PATH": str(tmp_path) + os.pathsep + os.environ["PATH"], "GITHUB_OUTPUT": str(output)},
        capture_output=True, text=True, check=False,
    )
    assert (result.returncode == 0) is valid
    if valid:
        assert output.read_text() == f"uid={uid}\ngid={gid}\n"
    else:
        assert not output.exists()


def test_mochi_gui_rejects_changed_arch_package_before_extraction(tmp_path: Path) -> None:
    """An archive mismatch must fail before either extraction or Cargo setup."""
    affected = jobs((WORKFLOWS / "pr.yml").read_text())["rust_affected"]
    assert "if: matrix.lane == 'services'" in affected
    assert "run: bash ci/install_arch_fontconfig.sh" in affected
    commands = {
        "pacman": f"printf '%s\\n' 'fontconfig fontconfig.pkg.tar.zst {'0' * 64}'",
        "curl": 'while [[ "$1" != --output ]]; do shift; done\nprintf changed > "$2"',
        "tar": f'touch "{tmp_path / "extracted"}"',
    }
    for name, body in commands.items():
        tool = tmp_path / name
        tool.write_text(f"#!/usr/bin/env bash\nset -eu\n{body}\n")
        tool.chmod(0o755)
    output = tmp_path / "github-env"
    result = subprocess.run(
        ["bash", "ci/install_arch_fontconfig.sh"], cwd=ROOT,
        env={**os.environ, "PATH": f"{tmp_path}:{os.environ['PATH']}",
             "RUNNER_TEMP": str(tmp_path), "GITHUB_ENV": str(output)},
        capture_output=True, text=True, check=False,
    )
    assert result.returncode != 0
    assert "FAILED" in result.stdout
    assert not (tmp_path / "extracted").exists()
    assert not output.exists()


def test_qualified_openssh_is_only_mounted_for_the_cli_package():
    source = (WORKFLOWS / "pr.yml").read_text()
    option = "openssh-client: ${{ contains(format(',{0},', matrix.packages), ',iroha_cli_lib,') }}"
    assert source.count(option) == 1
    swap = jobs(source)["rust_affected_swap"]
    assert option in swap and "docker exec -i --user 0" not in swap
    node = jobs((WORKFLOWS / "rust_node_tests.yml").read_text())
    assert option.replace("matrix.packages", "inputs.packages") in node["build"]
    worker = option.replace("matrix.packages", "inputs.packages").replace(
        "contains(", "matrix.group == 'other' && contains(")
    assert worker in node["tests"]
    archive = (ROOT / ".github/actions/start-archived-test-container/action.yml").read_text()
    assert "openssh-client: ${{ inputs.openssh-client }}" in archive
    action = (ROOT / ".github/actions/start-core-test-container/action.yml").read_text()
    assert "default: 'false'" in action.split("  openssh-client:", 1)[1].split("runs:", 1)[0]
    assert 'if [[ "$OPENSSH_CLIENT" == true ]]; then' in action
    assert 'bash ci/stage_arch_openssh_client.sh "$CI_IMAGE"' in action
    assert 'type=bind,src=$client,dst=/usr/bin/ssh,readonly' in action
    assert 'docker run "${mounts[@]}" --detach --name iroha-core-tests' in action


@pytest.mark.parametrize("selection", ["valid", "tampered", "extra", "empty", "wrong-package"])
def test_qualified_openssh_stages_only_the_verified_client(tmp_path, selection):
    import hashlib
    import io
    import tarfile

    package = "openssh-10.6p1-2-x86_64.pkg.tar.zst"
    archive = tmp_path / "input.tar"
    with tarfile.open(archive, "w") as bundle:
        for name in ("ssh", "sshd"):
            data = name.encode()
            member = tarfile.TarInfo(f"usr/bin/{name}")
            member.size = len(data)
            bundle.addfile(member, io.BytesIO(data))
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    row = {
        "valid": f"{package} {digest}\n",
        "tampered": f"{package} {'0' * 64}\n",
        "extra": f"{package} {digest}\n{package} {digest}\n",
        "empty": "",
        "wrong-package": f"../{package} {digest}\n",
    }[selection]
    (tmp_path / "selection").write_text(row)
    commands = {
        "docker": (
            '[[ "$*" == "run --rm --network none --user $(id -u):$(id -g) frozen-image '
            'pacman -Sddp --print-format %f %h openssh" ]]\ncat "$RUNNER_TEMP/selection"'
        ),
        "curl": (
            'while [[ "$1" != --output ]]; do shift; done\n'
            f'[[ "$3" == "https://archive.archlinux.org/packages/o/openssh/{package}" ]]\n'
            'cp "$RUNNER_TEMP/input.tar" "$2"'
        ),
    }
    for name, body in commands.items():
        tool = tmp_path / name
        tool.write_text(f"#!/usr/bin/env bash\nset -eu\n{body}\n")
        tool.chmod(0o755)
    result = subprocess.run(
        ["bash", "ci/stage_arch_openssh_client.sh", "frozen-image"], cwd=ROOT,
        env={**os.environ, "PATH": f"{tmp_path}:{os.environ['PATH']}", "RUNNER_TEMP": str(tmp_path)},
        capture_output=True, text=True, check=False,
    )
    if selection == "valid":
        assert result.returncode == 0, result.stderr
        client = Path(result.stdout.strip())
        assert client.read_bytes() == b"ssh"
        assert client.stat().st_mode & 0o777 == 0o555
        assert not list(tmp_path.rglob("sshd"))
    else:
        assert result.returncode != 0
        assert not list(tmp_path.rglob("ssh"))
