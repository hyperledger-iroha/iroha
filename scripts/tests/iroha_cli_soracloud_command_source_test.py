#!/usr/bin/env python3
"""Protect the typed SoraCloud CLI command corridor and its test contracts."""

from __future__ import annotations

import hashlib
import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SOURCE_PATH = REPO_ROOT / "integration_tests/tests/iroha_cli.rs"
PREIMAGE_SHA256 = "aa1a2f2e6113915b33107d68d255f66194bd3813f853bd031125fe4459a57d43"

HELPER_START = "struct SoracloudCli<'a>"
HELPER_END = "async fn wait_for_soracloud_json_command"
HELPER_HASH = "87a553bd468396a9a76c4ad7544ecb74dbbcf571743477829d3b27d9ce1b3c80"

TRAINING_TEST = "soracloud_training_and_model_weight_lifecycle_use_live_torii_control_plane"
TRAINING_SCENARIO = "run_soracloud_training_and_model_weight_lifecycle"

# Hash, bounded-success calls, bounded raw calls, shared success assertions, live network.
FUNCTION_CONTRACTS = {'soracloud_status_uses_live_torii_control_plane': ('4e4817290b210fcf8e7290a556a04959ee05a0c357413208c659b4e36f8d351d',
                                                    0,
                                                    1,
                                                    0,
                                                    True),
 'soracloud_mutations_use_live_torii_control_plane': ('3a1a503b6e728fc7c2cc4912016ad446792a98d292be940bd1b3304a045a95a0',
                                                      0,
                                                      0,
                                                      4,
                                                      True),
 'soracloud_scr_host_admission_rejects_invalid_manifests_live_torii_control_plane': ('8838a8ce486cb4580d602439670da50f9eb6ae0749a1b0cf1e3df6ccf588e9c1',
                                                                                     0,
                                                                                     2,
                                                                                     0,
                                                                                     True),
 TRAINING_TEST: ('e645117ad3f48822f2616b511790e2614ee14e70999b0b59e90b3e71a138eead',
                 18,
                 0,
                 0,
                 True),
 'soracloud_hf_shared_lease_commands_use_live_torii_control_plane': ('3eca753c1319a0187e2c78f045c74b01d1ccd0ebdb4f10f98ce7798725065e93',
                                                                     0,
                                                                     0,
                                                                     6,
                                                                     True),
 'soracloud_hf_pre_expiry_renewal_queues_and_promotes_next_window': ('e285bd1a4e513c9e338f8469c7370e13a527caadb424eb9360ecdfb771b7c4ee',
                                                                     0,
                                                                     0,
                                                                     4,
                                                                     True),
 'soracloud_hf_shared_lease_prorates_refunds_across_multiple_accounts': ('cd308d2a17e5d753c1186e2f198baba89f19b438d489302f4c151da3a54db27f',
                                                                         0,
                                                                         0,
                                                                         3,
                                                                         True),
 'soracloud_templates_deploy_site_and_webapp_with_rollout_and_rollback': ('6f76150df44505462226d5d0cf6f0381e8ae3a9d1fab96095bed6bad10d77296',
                                                                          8,
                                                                          0,
                                                                          0,
                                                                          True),
 'soracloud_agent_autonomy_controls_use_live_torii_control_plane': ('09f64faf178a03eeb8452411f2fbf54504fd16a4f0b54190d45af4cef3d9c39c',
                                                                    4,
                                                                    0,
                                                                    0,
                                                                    True),
 'soracloud_agent_wallet_mailbox_and_lease_recovery_use_live_torii_control_plane': ('987e8499d087824b6f759bfe675b7bcc3aa7a0cbdf9d34da1e7cdf4047c5a7f1',
                                                                                    11,
                                                                                    1,
                                                                                    0,
                                                                                    True),
 'soracloud_agent_runtime_state_recovers_after_peer_restart_live_torii_control_plane': ('ef82fcc802eebf7a41ad12fc25485eb4ac9e0d170c82ff35a79a96679bd52b7e',
                                                                                        12,
                                                                                        0,
                                                                                        0,
                                                                                        True),
 'soracloud_agent_autonomy_control_commands_require_torii_url': ('e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
                                                                 0,
                                                                 0,
                                                                 0,
                                                                 False),
 'soracloud_agent_wallet_and_mailbox_commands_require_torii_url': ('e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
                                                                   0,
                                                                   0,
                                                                   0,
                                                                   False),
 'soracloud_agent_lease_commands_require_torii_url': ('e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
                                                      0,
                                                      0,
                                                      0,
                                                      False),
 'soracloud_hf_shared_lease_commands_require_torii_url': ('786257b45b50dc1d9fb961f8bd79764d912c0041c1ced3db35d02b4cea7aac88',
                                                          0,
                                                          0,
                                                          0,
                                                          False)}

REQUIRED_HELPER_TOKENS = (
    "cwd: &'a Path",
    "config: &'a ProgramConfig",
    '.current_dir(self.cwd)',
    '.args(["--fee-payer", "authority"])',
    '.arg("soracloud");',
    "command.envs(self.config.envs());",
    "Ok(tokio_output_with_timeout(command, process_timeout()).await?)",
    "failure_context: &'static str",
    "output.status.success()",
    '"{context} failed with status {} and stderr: {}"',
    "$(command.arg($arg);)+",
    "$cli.bounded_output(command).await?",
    "assert_soracloud_success(&output, case.failure_context);",
)

REQUIRED_SECURITY_TOKENS = (
    "!over_cap_deploy.status.success()",
    "!no_write_deploy.status.success()",
    '.get("revoked_policy_capability_count")',
    "!expired_wallet.status.success()",
    'contains("resources.cpu_millis exceeds SCR cap")',
    'contains("binding `session_store` requires mutable writes (`ReadWrite`)")',
    '"agent.autonomy.run"',
    'contains("lease expired")',
)

FORBIDDEN_HELPER_TOKENS = (
    "Box<dyn Fn",
    "Box<dyn FnMut",
    "impl Fn",
    "callback:",
    "custom_body:",
    "escape_hatch",
)

# The raw Tokio command and its removed timeout extension bypass the resolved CLI program.
RETIRED_HELPER_TOKENS = (
    "tokio::process::Command",
    "command.bounded_output()",
)


class GuardError(AssertionError):
    """Raised when the protected SoraCloud CLI source contract changes."""


def _normalized_hash(source: str) -> str:
    return hashlib.sha256(re.sub(r"\s+", "", source).encode()).hexdigest()


def _skip_rust_non_code(source: str, index: int) -> int | None:
    if source.startswith("//", index):
        newline = source.find("\n", index + 2)
        return len(source) if newline < 0 else newline + 1
    if source.startswith("/*", index):
        depth = 1
        cursor = index + 2
        while cursor < len(source):
            if source.startswith("/*", cursor):
                depth += 1
                cursor += 2
            elif source.startswith("*/", cursor):
                depth -= 1
                cursor += 2
                if depth == 0:
                    return cursor
            else:
                cursor += 1
        return len(source)
    for prefix in ("br", "r"):
        if source.startswith(prefix, index):
            cursor = index + len(prefix)
            while cursor < len(source) and source[cursor] == "#":
                cursor += 1
            if cursor < len(source) and source[cursor] == '"':
                hashes = cursor - index - len(prefix)
                terminator = '"' + "#" * hashes
                end = source.find(terminator, cursor + 1)
                return len(source) if end < 0 else end + len(terminator)
    if source[index : index + 1] not in {'"', "'"}:
        return None
    quote = source[index]
    cursor = index + 1
    while cursor < len(source):
        if source[cursor] == "\\":
            cursor += 2
            continue
        if source[cursor] == quote:
            return cursor + 1
        cursor += 1
    return len(source)


def _matching_brace(source: str, open_index: int) -> int:
    pairs = {"(": ")", "[": "]", "{": "}"}
    stack = [pairs[source[open_index]]]
    cursor = open_index + 1
    while cursor < len(source):
        skipped = _skip_rust_non_code(source, cursor)
        if skipped is not None:
            cursor = skipped
            continue
        character = source[cursor]
        if character in pairs:
            stack.append(pairs[character])
        elif character in ")]}":
            if not stack or character != stack.pop():
                raise GuardError("mismatched Rust delimiter in protected function")
            if not stack:
                return cursor
        cursor += 1
    raise GuardError("unterminated Rust function body")


def _function(source: str, name: str, *, asynchronous: bool = True) -> tuple[str, int]:
    pattern = re.compile(rf"(?m)^(async )?fn {re.escape(name)}\b")
    matches = list(pattern.finditer(source))
    if len(matches) != 1 or bool(matches[0].group(1)) != asynchronous:
        raise GuardError(f"{name}: missing, duplicate or incorrect function definition")
    start = matches[0].start()
    open_index = source.find("{", matches[0].end())
    if open_index < 0:
        raise GuardError(f"{name}: missing function body")
    end = _matching_brace(source, open_index)
    return source[start : end + 1], start


def _ordered_attributes(source: str, function_start: int) -> tuple[str, ...]:
    lines = source[:function_start].splitlines()
    attributes = []
    cursor = len(lines) - 1
    while cursor >= 0 and lines[cursor].strip().startswith("#["):
        attributes.append(lines[cursor].strip())
        cursor -= 1
    return tuple(reversed(attributes))


def _scenario(source: str, name: str) -> str:
    """Check the libtest entry point before inspecting the commands it runs."""
    if name == TRAINING_TEST:
        wrapper, start = _function(source, name, asynchronous=False)
        expected = f"""fn {name}() -> eyre::Result<()> {{
            iroha_test_network::run_on_network_test_stack(
                stringify!({name}),
                &mut tokio::runtime::Builder::new_current_thread(),
                {TRAINING_SCENARIO},
            )
        }}"""
        if (
            _ordered_attributes(source, start) != ("#[test]",)
            or _normalized_hash(wrapper) != _normalized_hash(expected)
        ):
            raise GuardError(f"{name}: dedicated stack test wrapper changed")
        body_name, attributes = TRAINING_SCENARIO, ()
    else:
        body_name, attributes = name, ("#[tokio::test]",)
    function, start = _function(source, body_name)
    if _ordered_attributes(source, start) != attributes:
        raise GuardError(f"{body_name}: ordered test attributes changed")
    return function


def _contract_surface(function: str) -> str:
    """Bind ordered bounded commands, diagnostics and direct security assertions."""
    calls = []
    for match in re.finditer(
        r"\b(?:run_bounded_soracloud_(?:command|success)!|assert(?:_eq|_ne)?!|"
        r"assert_soracloud_success|SoracloudSuccessCase::new)\s*\(", function
    ):
        opening = function.index("(", match.start(), match.end())
        closing = _matching_brace(function, opening)
        calls.append(re.sub(r"\s+", "", function[match.start():closing + 1]))
    return hashlib.sha256("\0".join(calls).encode()).hexdigest()


def _helper_region(source: str) -> str:
    if source.count(HELPER_START) != 1 or source.count(HELPER_END) != 1:
        raise GuardError("typed command helper markers must occur exactly once")
    start = source.index(HELPER_START)
    end = source.index(HELPER_END, start)
    return source[start:end]


def validate_source(source: str) -> None:
    helper = _helper_region(source)
    if _normalized_hash(helper) != HELPER_HASH:
        raise GuardError("typed SoraCloud command helper changed")
    for token in REQUIRED_HELPER_TOKENS:
        if token not in helper:
            raise GuardError(f"typed helper lost semantic token {token!r}")
    for token in FORBIDDEN_HELPER_TOKENS:
        if token in helper:
            raise GuardError(f"typed helper gained callback escape hatch {token!r}")
    for token in RETIRED_HELPER_TOKENS:
        if token in helper:
            raise GuardError(f"typed helper reintroduced retired command path {token!r}")

    protected_functions = []
    for name, (expected_hash, success_count, raw_count, assertion_count, live) in (
        FUNCTION_CONTRACTS.items()
    ):
        function = _scenario(source, name)
        protected_functions.append(function)
        if _contract_surface(function) != expected_hash:
            raise GuardError(f"{name}: command/assertion contract changed")
        observed = (
            function.count("run_bounded_soracloud_success!("),
            function.count("run_bounded_soracloud_command!("),
            function.count("assert_soracloud_success("),
        )
        if observed != (success_count, raw_count, assertion_count):
            raise GuardError(f"{name}: command corridor inventory changed: {observed}")
        if "tokio::process::Command::new(program())" in function:
            raise GuardError(f"{name}: direct bounded command skeleton returned")
        peer_count = function.count(".with_min_peers(4)")
        if peer_count != int(live):
            raise GuardError(f"{name}: four-peer live-network contract changed")
        context_pattern = re.compile(rf"stringify!\s*\(\s*{re.escape(name)}\s*\)")
        if live and len(context_pattern.findall(function)) != 1:
            raise GuardError(f"{name}: sandbox network context changed")

    protected = helper + "".join(protected_functions)
    for token in REQUIRED_SECURITY_TOKENS:
        if token not in protected:
            raise GuardError(f"SoraCloud adversarial contract lost token {token!r}")


def _replace_once(source: str, old: str, new: str) -> str:
    if source.count(old) != 1:
        raise AssertionError(f"mutation preimage must occur once: {old!r}")
    return source.replace(old, new, 1)


def _replace_in_function(source: str, name: str, old: str, new: str) -> str:
    function, _start = _function(source, name)
    if function.count(old) != 1:
        raise AssertionError(f"{name}: mutation preimage must occur once: {old!r}")
    return source.replace(function, function.replace(old, new, 1), 1)


class IrohaCliSoracloudCommandSourceTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.source = SOURCE_PATH.read_text()

    def assert_rejected(self, mutated: str) -> None:
        with self.assertRaises(GuardError):
            validate_source(mutated)

    def test_current_source_preserves_soracloud_command_contracts(self) -> None:
        validate_source(self.source)

    def test_preimage_identity_is_frozen(self) -> None:
        self.assertEqual(
            PREIMAGE_SHA256,
            "aa1a2f2e6113915b33107d68d255f66194bd3813f853bd031125fe4459a57d43",
        )

    def test_name_mutation_is_rejected(self) -> None:
        name = next(iter(FUNCTION_CONTRACTS))
        self.assert_rejected(_replace_once(self.source, f"async fn {name}", f"async fn {name}_x"))

    def test_ordered_attribute_mutation_is_rejected(self) -> None:
        name = next(iter(FUNCTION_CONTRACTS))
        old = f"#[tokio::test]\nasync fn {name}"
        self.assert_rejected(_replace_once(self.source, old, old.replace("tokio::test", "test")))

    def test_training_wrapper_must_run_the_live_scenario(self) -> None:
        self.assert_rejected(_replace_once(
            self.source, f"{TRAINING_SCENARIO},", "|| async { Ok(()) },"
        ))

    def test_training_wrapper_cannot_be_ignored(self) -> None:
        entry = f"#[test]\nfn {TRAINING_TEST}"
        self.assert_rejected(_replace_once(self.source, entry, f"#[ignore]\n{entry}"))

    def test_training_scenario_must_remain_an_ungated_async_function(self) -> None:
        scenario = f"async fn {TRAINING_SCENARIO}"
        self.assert_rejected(_replace_once(self.source, scenario, f"#[cfg(any())]\n{scenario}"))

    def test_four_peer_mutation_is_rejected(self) -> None:
        name = "soracloud_status_uses_live_torii_control_plane"
        mutated = _replace_in_function(
            self.source,
            name,
            ".with_min_peers(4)",
            ".with_min_peers(3)",
        )
        self.assert_rejected(mutated)

    def test_argument_order_mutation_is_rejected(self) -> None:
        old = (
            'SoracloudSuccessCase::new("training-job-start #1");\n'
            '        "model", "training-job-start",'
        )
        new = old.replace('"model", "training-job-start"', '"training-job-start", "model"')
        self.assert_rejected(_replace_once(self.source, old, new))

    def test_success_diagnostic_mutation_is_rejected(self) -> None:
        old = 'SoracloudSuccessCase::new("training-job-start #1")'
        self.assert_rejected(_replace_once(self.source, old, old.replace("#1", "#2")))

    def test_expected_failure_polarity_mutation_is_rejected(self) -> None:
        old = "!over_cap_deploy.status.success()"
        self.assert_rejected(_replace_once(self.source, old, old.removeprefix("!")))

    def test_control_plane_diagnostic_mutation_is_rejected(self) -> None:
        old = 'assert_soracloud_success(&deploy, "hf-join");'
        self.assert_rejected(_replace_once(self.source, old, old.replace("hf-join", "hf-status")))

    def test_command_fee_payer_must_be_the_authority(self) -> None:
        old = '.args(["--fee-payer", "authority"])'
        helper = _helper_region(self.source)
        changed = _replace_once(helper, old, old.replace("authority", "sponsor"))
        self.assert_rejected(_replace_once(self.source, helper, changed))

    def test_lease_audit_action_cannot_be_replaced_by_the_command_label(self) -> None:
        name = "soracloud_hf_shared_lease_commands_use_live_torii_control_plane"
        original = 'join_payload\n            .get("latest_audit_event")'
        self.assert_rejected(_replace_in_function(
            self.source, name, original, original.replace("latest_audit_event", "action")
        ))

    def test_helper_argument_emission_mutation_is_rejected(self) -> None:
        old = "$(command.arg($arg);)+"
        self.assert_rejected(_replace_once(self.source, old, "$(command.args([$arg]);)+"))

    def test_callback_escape_hatch_is_rejected(self) -> None:
        old = "struct SoracloudSuccessCase {"
        mutated = _replace_once(
            self.source,
            old,
            "struct SoracloudSuccessCase {\n    callback: Box<dyn Fn()>,",
        )
        self.assert_rejected(mutated)

    def test_sandbox_context_mutation_is_rejected(self) -> None:
        name = "soracloud_status_uses_live_torii_control_plane"
        old = f"stringify!({name})"
        self.assert_rejected(_replace_once(self.source, old, '"wrong-network-context"'))

    def test_whitespace_growth_preserves_command_contract(self) -> None:
        validate_source(self.source + "\n" * 25_000)


if __name__ == "__main__":
    unittest.main()
