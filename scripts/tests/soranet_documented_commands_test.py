"""Operator documents name only commands, options and settings that the programs accept."""

from __future__ import annotations

import functools
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SORAFS_CLI = ROOT / "crates/sorafs_orchestrator/src/bin/sorafs_cli.rs"
IROHA_SORAFS = ROOT / "crates/iroha_cli/src/commands/sorafs.rs"
RELAY = ROOT / "tools/soranet-relay/src/main.rs"
RELAY_CONFIG = ROOT / "tools/soranet-relay/src/config.rs"
VPN_BACKEND = ROOT / "tools/sora-vpn-backend/src/daemon.rs"
DEPLOY = ROOT / "tools/soranet-relay/deploy"


@functools.cache
def documents() -> dict[str, str]:
    listed = subprocess.run(
        ["git", "ls-files", "-z", "--", "specs/*.md", "docs/*.md", "tools/*.md"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout.split("\0")
    paths = [ROOT / name for name in listed if name]
    return {
        path.relative_to(ROOT).as_posix(): path.read_text(encoding="utf-8")
        for path in paths
        if path.is_file()
    }


def sorafs_cli_commands(source: str) -> set[str]:
    """Return the first-level commands: the arms of the `match` that starts with `car`."""
    first = re.search(r'^( +)"car" => ', source, re.MULTILINE)
    assert first is not None
    table = source[first.start() :]
    end = re.search(rf"^{first.group(1)[4:]}\}}", table, re.MULTILINE)
    assert end is not None
    return set(re.findall(rf'^{first.group(1)}"([a-z-]+)" =>', table[: end.start()], re.MULTILINE))


def unknown_sorafs_cli_commands(texts: dict[str, str], known: set[str]) -> list[str]:
    """Look at code only: a command starts a line or follows a backtick, `$ ` or `-- `."""
    used = re.compile(r"(?:^[ \t]*|`|\$ |-- )sorafs_cli[ \t]+([a-z][a-z-]+)\b", re.MULTILINE)
    return [
        f"{name}: sorafs_cli {command}"
        for name, text in texts.items()
        for command in used.findall(text)
        if command not in known
    ]


def unit_settings(name: str) -> dict[str, str]:
    lines = (DEPLOY / "systemd" / name).read_text(encoding="utf-8").splitlines()
    return dict(line.split("=", 1) for line in lines if "=" in line and line[0] != "#")


def test_the_unit_of_the_vpn_exit_fits_the_backend() -> None:
    source = VPN_BACKEND.read_text(encoding="utf-8")
    unit = unit_settings("sora-vpn-backend.service")
    example = (DEPLOY / "systemd/vpn-backend.env.example").read_text(encoding="utf-8")
    named = set(re.findall(r"\bSORANET_VPN_BACKEND_\w+(?==)", example))
    assert "SORANET_VPN_BACKEND_BOOTSTRAP_SECRET_PATH" in named
    assert named <= set(re.findall(r'env = "(\w+)"', source))

    # The relay opens the socket through this group.
    assert unit["Group"] == unit_settings("soranet-relay.service")["Group"]
    defaults = re.findall(r'const DEFAULT_\w+: &str = "(?:unix:)?(/[^"]+)";', source)
    assert len(defaults) == 2
    assert unit["ProtectSystem"] == "strict"
    for path in defaults:
        assert Path(unit["ReadWritePaths"]) in Path(path).parents, path

    # The backend sets `net.*.forwarding` in the network of the host, and needs `/dev/net/tun`.
    assert unit["CapabilityBoundingSet"].split() == ["CAP_NET_ADMIN", "CAP_NET_RAW"]
    assert unit["DeviceAllow"] == "/dev/net/tun rw"
    broken_by = {"ProtectKernelTunables", "PrivateNetwork", "PrivateDevices", "PrivateUsers"}
    assert broken_by.isdisjoint(unit)

    # A session has a socket, an interface and at times a command with up to seven descriptors.
    sessions = re.search(r"MAX_CONCURRENT_SESSIONS_V1: usize = (\d+);", source)
    assert sessions is not None
    assert int(unit["LimitNOFILE"]) >= 2 * 9 * int(sessions.group(1))


def test_sorafs_cli_commands_exist() -> None:
    known = sorafs_cli_commands(SORAFS_CLI.read_text(encoding="utf-8"))
    assert {"fetch", "proxy", "governance"} <= known
    assert unknown_sorafs_cli_commands(documents(), known) == []


def test_an_unknown_command_is_found() -> None:
    texts = {"a.md": "Run `sorafs_cli config set` now.\n  sorafs_cli fetch --plan=x\n"}
    assert unknown_sorafs_cli_commands(texts, {"fetch"}) == ["a.md: sorafs_cli config"]


def test_guard_directory_commands_exist() -> None:
    source = IROHA_SORAFS.read_text(encoding="utf-8")
    body = re.search(r"pub enum GuardDirectoryCommand \{(.*?)^\}", source, re.DOTALL | re.MULTILINE)
    assert body is not None
    known = {name.lower() for name in re.findall(r"^ +([A-Z][a-z]+)\(", body.group(1), re.MULTILINE)}
    used = {
        command
        for text in documents().values()
        for command in re.findall(r"iroha app sorafs guard-directory ([a-z-]+)", text)
    }
    assert "verify" in used
    assert used <= known


def commands_without_app(texts: dict[str, str]) -> list[str]:
    """`sorafs` is a command of `iroha app`; `iroha sorafs` does not exist."""
    return [
        f"{name}: iroha {command}"
        for name, text in texts.items()
        for command in re.findall(r"\biroha\s+(sorafs\s+[a-z-]+)", text)
    ]


def test_soranet_documents_name_the_whole_command() -> None:
    assert commands_without_app({"a.md": "`iroha sorafs handshake show`"}) == ["a.md: iroha sorafs handshake"]
    assert commands_without_app({"a.md": "`iroha app sorafs handshake show`"}) == []
    ours = {name: text for name, text in documents().items() if re.search(r"soranet|sora-vpn|soradns", name)}
    assert "specs/soranet_handshake.md" in ours
    assert commands_without_app(ours) == []


def test_relay_options_exist() -> None:
    arguments = re.search(r"^struct Args \{(.*?)^\}", RELAY.read_text(encoding="utf-8"), re.DOTALL | re.MULTILINE)
    assert arguments is not None
    known = {
        f"--{name.replace('_', '-')}" for name in re.findall(r"^    ([a-z_]+): ", arguments.group(1), re.MULTILINE)
    }
    assert "--config" in known
    used = {
        option
        for text in documents().values()
        for option in re.findall(r"tools/soranet-relay (--[a-z-]+)|`soranet-relay (--[a-z-]+)", text)
    }
    assert {part for pair in used for part in pair if part} <= known | {"--help", "--version"}


def relay_settings(sources: list[str]) -> dict[str, dict[str, str]]:
    """Return the fields of every configuration type with the name of their own type."""
    settings: dict[str, dict[str, str]] = {}
    for source in sources:
        for name, body in re.findall(r"^pub(?:\(\w+\))? struct (\w+) \{\n(.*?)^\}", source, re.DOTALL | re.MULTILINE):
            fields = re.findall(r"^    pub(?:\(\w+\))? (\w+): ([^\n]+),$", body, re.MULTILINE)
            settings[name] = {field: re.findall(r"\w+", kind)[-1] for field, kind in fields}
    return settings


def unknown_settings(text: str, settings: dict[str, dict[str, str]]) -> list[str]:
    """Follow each `section.name` in backticks that starts with a section of the relay."""
    unknown = []
    for name in re.findall(r"`([a-z]\w*(?:\.[a-z]\w*)+)(?:\s*[=:][^`]*)?`", text):
        kind = "RelayConfig"
        for part in name.split("."):
            fields = settings.get(kind)
            if fields is None or part not in fields:
                if kind != "RelayConfig":
                    unknown.append(name)
                break
            kind = fields[part]
    return unknown


def test_relay_settings_exist() -> None:
    sources = [
        RELAY_CONFIG,
        *sorted(RELAY_CONFIG.with_suffix("").glob("*.rs")),
        RELAY_CONFIG.with_name("incentive_log.rs"),
    ]
    settings = relay_settings([path.read_text(encoding="utf-8") for path in sources])
    kinds = {kind for fields in settings.values() for kind in fields.values() if kind.endswith("Config")}
    assert kinds <= set(settings), "a section is defined in another file"
    assert unknown_settings("`privacy.bucket_secs`, `pow.puzzle.lanes: 1`, `other.name`", settings) == []
    assert unknown_settings("`privacy.no_such`, `pow.puzzle.no_such = 1`", settings) == [
        "privacy.no_such",
        "pow.puzzle.no_such",
    ]
    found = {
        (name, setting)
        for name, text in documents().items()
        if "soranet" in name
        for setting in unknown_settings(text, settings)
    }
    # The orchestrator has its own section `compliance`. The handshake text calls the filter rejected.
    allowed = {"compliance.attestations", "pow.replay_filter"}
    assert {entry for entry in found if entry[1] not in allowed} == set()


def unknown_test_filters(texts: dict[str, str], known: str) -> list[str]:
    """Return the name filters of `cargo test` that select nothing: such a command succeeds."""
    with_value = {"-p", "--package", "--features", "--test", "--bin"}
    unknown = []
    for name, text in texts.items():
        joined = re.sub(r"\\\n\s*", " ", text)
        for command in re.findall(r"cargo test ([^`\n|&;#]*)", joined):
            words = command.rstrip(" .,)").split()
            for before, word in zip(["", *words], words):
                is_filter = re.fullmatch(r"[a-z][a-z0-9_:]*", word) is not None
                if is_filter and before not in with_value and word.split("::")[-1] not in known:
                    unknown.append(f"{name}: {word}")
    return unknown


def test_documented_tests_exist() -> None:
    texts = {name: text for name, text in documents().items() if "soranet" in name}
    kit = ROOT / "xtask/templates/soranet_testnet"
    texts |= {path.name: path.read_text(encoding="utf-8") for path in kit.glob("*.md")}
    sources = [
        path.read_text(encoding="utf-8")
        for folder in ("crates", "tools")
        for package in (ROOT / folder).iterdir()
        if re.search("soranet|sorafs|vpn|crypto|data_model", package.name)
        for path in package.glob("**/*.rs")
    ]
    names = re.findall(r"\b(?:fn|mod) ([a-z][a-z0-9_]+)", "\n".join(sources))
    assert unknown_test_filters(texts, "\n".join(names)) == []


def test_a_filter_without_a_test_is_found() -> None:
    texts = {
        "a.md": "`cargo test -p relay -- --ignored smoke` and\n"
        "cargo test -p relay --test whole \\\n  routes::real\n"
    }
    assert unknown_test_filters(texts, "real\nwhole_session") == ["a.md: smoke"]


def test_the_rendered_testnet_kit_is_current() -> None:
    source = ROOT / "xtask/src/soranet_testnet.rs"
    listed = re.findall(
        r'\(\s*"([^"]+)",\s*include_str!\("([^"]+)"\)', source.read_text(encoding="utf-8")
    )
    kit = ROOT / "fixtures/documentation/soranet_testnet_operator_kit"
    assert sorted(name for name, _ in listed) == sorted(path.name for path in kit.iterdir())
    for name, template in listed:
        assert (kit / name).read_bytes() == (source.parent / template).read_bytes(), name


def test_the_testnet_dashboard_reads_histograms_by_their_series() -> None:
    metrics = (ROOT / "crates/iroha_telemetry/src/metrics.rs").read_text(encoding="utf-8")
    kinds = dict(re.findall(r"pub ([a-z0-9_]+): ([a-z_]+)\(", metrics))
    for path in (
        "dashboard_templates/soranet_testnet_overview.json",
        "alert_templates/soranet_testnet_rules.yml",
    ):
        text = (ROOT / path).read_text(encoding="utf-8")
        for metric in re.findall(r"(?<!:)\b(?:soranet|sorafs)_[a-z0-9_]+(?=\{)", text):
            stem = re.sub(r"_(bucket|sum|count)$", "", metric)
            assert stem in kinds, f"{path}: nothing produces {metric}"
            assert (stem != metric) == kinds[stem].startswith("histogram"), f"{path}: {metric}"
