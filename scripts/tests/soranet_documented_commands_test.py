"""Operator documents name only commands, options and settings that the programs accept."""

from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SORAFS_CLI = ROOT / "crates/sorafs_orchestrator/src/bin/sorafs_cli.rs"
IROHA_SORAFS = ROOT / "crates/iroha_cli/src/commands/sorafs.rs"
RELAY = ROOT / "tools/soranet-relay/src/main.rs"
RELAY_CONFIG = ROOT / "tools/soranet-relay/src/config.rs"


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
