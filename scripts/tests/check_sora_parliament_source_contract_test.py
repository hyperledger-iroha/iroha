"""Mutation coverage for constructor-authenticated Parliament source boundaries."""

from __future__ import annotations

import ast
import inspect
import re
import subprocess
import sys

import pytest

from scripts.formal import check_sora_parliament_source_contract as guard


OPAQUE_OWNERS = (
    (
        "crates/iroha_core/src/tle_release.rs",
        "AuthorizedTleReleaseContextV1",
        "/// Authorize a TLE release from one point-in-time committed state view.",
        "opaque release authorization",
        guard.require_opaque_release_authorizations,
    ),
    (
        "crates/iroha_core_timed_ovn/src/tle.rs",
        "ValidatedTleReleaseProjectionV1",
        "/// Closed failures while validating a public authenticated-broker projection.",
        "validated broker projection",
        guard.require_opaque_release_projection,
    ),
    (
        "crates/iroha_core/src/tle_release/casting.rs",
        "AuthorizedTimedOvnCastingContextV1",
        "/// Authorize and replay-validate one public timed-OVN casting context.",
        "opaque casting authorization",
        guard.require_opaque_casting_authorization,
    ),
)


@pytest.mark.parametrize("owner", OPAQUE_OWNERS, ids=lambda owner: owner[1])
def test_opaque_authorization_source_baseline(owner: tuple) -> None:
    """The actual production owner passes before any mutation is considered."""
    path, _, _, _, check = owner
    check(guard.read(path))


@pytest.mark.parametrize("owner", OPAQUE_OWNERS, ids=lambda owner: owner[1])
@pytest.mark.parametrize("trait", ("SerializePayload", "DeserializePayload"))
@pytest.mark.parametrize("implementation", ("derive", "manual"))
def test_opaque_authorizations_reject_payload_codecs(
    owner: tuple, trait: str, implementation: str
) -> None:
    """Neither a derive attribute nor an impl may make authorized state decodable."""
    path, name, end, label, check = owner
    source = guard.read(path)
    check(source)
    if implementation == "derive":
        declaration = f"pub struct {name} {{"
        assert source.count(declaration) == 1
        mutated = source.replace(
            declaration, f"#[derive(norito::{trait})]\n{declaration}", 1
        )
    else:
        assert source.count(end) == 1
        lifetime = "<'_>" if trait == "DeserializePayload" else ""
        mutated = source.replace(
            end, f"impl norito::{trait}{lifetime} for {name} {{}}\n\n{end}", 1
        )
    assert mutated != source
    with pytest.raises(RuntimeError, match=re.escape(f"{path}: {label} exposes {trait!r}")):
        check(mutated)


def test_opaque_checks_are_connected_to_production_entrypoint() -> None:
    """The production check invokes both independently tested authorization gates."""
    body = ast.parse(inspect.getsource(guard.main))
    calls = [node.func.id for node in ast.walk(body) if isinstance(node, ast.Call)
             and isinstance(node.func, ast.Name)]
    assert calls.count("require_opaque_release_authorizations") == 1
    assert calls.count("require_opaque_release_projection") == 1
    assert calls.count("require_opaque_casting_authorization") == 1


TYPES_PATH = "crates/iroha_data_model/src/governance/types.rs"
WORLD_PATH = "crates/iroha_core/src/smartcontracts/isi/world.rs"
ENDORSEMENT_ORDER = """!public_finding
                    .endorsing_assignments
                    .windows(2)
                    .all(|pair| pair[0] < pair[1])"""


def test_complete_source_contract_baseline() -> None:
    """Exercise every production binding so drift outside the focused gates is visible."""
    assert guard.main() == 0


def test_parliament_attempt_read_bound_baseline_and_entrypoint() -> None:
    """The original handler owns the bound without a retired next-handler marker."""
    source = guard.read("crates/iroha_torii/src/gov.rs")
    guard.require_parliament_attempt_read_bound(source)
    body = ast.parse(inspect.getsource(guard.main))
    calls = [node for node in ast.walk(body) if isinstance(node, ast.Call)
             and isinstance(node.func, ast.Name)
             and node.func.id == "require_parliament_attempt_read_bound"]
    assert len(calls) == 1
    assert ast.unparse(calls[0]) == "require_parliament_attempt_read_bound(torii_gov)"


@pytest.mark.parametrize("mutation", (
    "unbounded", "foreign_attempt", "foreign_limit", "foreign_result", "disabled",
    "nested", "quoted_only", "duplicate", "shadowed_later", "dead_bound",
    "shadowed_attempt", "shadowed_payload", "early_response",
))
def test_parliament_attempt_read_bound_rejects_decoys_and_foreign_inputs(mutation: str) -> None:
    """Only one unconditional handler may encode its original attempt with the protocol cap."""
    path = "crates/iroha_torii/src/gov.rs"
    source = guard.read(path)
    guard.require_parliament_attempt_read_bound(source)
    declaration = "pub async fn handle_gov_parliament_attempt_read("
    item = guard.rust_item(source, declaration, path)
    if mutation == "unbounded":
        changed = item.replace("norito::core::to_bytes_bounded(", "norito::core::to_bytes(", 1)
    elif mutation == "foreign_attempt":
        changed = item.replace("        attempt,\n", "        foreign_attempt,\n", 1)
    elif mutation == "foreign_limit":
        changed = item.replace("MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1", "usize::MAX", 1)
    elif mutation == "foreign_result":
        changed = item.replace("hex::encode(state_payload)", "hex::encode(foreign_payload)", 1)
    elif mutation == "disabled":
        changed = "#[cfg(any())]\n" + item
    elif mutation == "nested":
        changed = "mod disconnected {\n" + item + "\n}"
    elif mutation == "quoted_only":
        changed = 'const DECOY: &str = r###"' + item + '"###;'
    elif mutation == "duplicate":
        changed = item + "\n#[cfg(any())]\n" + item
    elif mutation == "shadowed_later":
        # A bounded call in an adjacent handler cannot repair this owner's bypass.
        changed = item.replace("norito::core::to_bytes_bounded(", "unbounded(", 1)
        changed += "\nfn foreign() { norito::core::to_bytes_bounded(attempt, MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1); }"
    elif mutation == "dead_bound":
        anchor = "let state_payload = norito::core::to_bytes_bounded("
        changed = item.replace(anchor, "if false { " + anchor, 1).replace(
            "    let required_bodies =", "    }\n    let state_payload = unbounded(attempt);\n    let required_bodies =", 1)
    elif mutation == "shadowed_attempt":
        changed = item.replace("    let state_payload =", "    let attempt = foreign_attempt;\n    let state_payload =", 1)
    elif mutation == "shadowed_payload":
        changed = item.replace("    Ok(JsonBody(ParliamentAttemptReadResponseV1 {",
                               "    let state_payload = foreign_payload;\n    Ok(JsonBody(ParliamentAttemptReadResponseV1 {", 1)
    else:
        changed = item.replace("    let view =", "    return foreign_response;\n    let view =", 1)
    assert changed != item
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_parliament_attempt_read_bound(source.replace(item, changed, 1))


QUEUE_GAS_PATHS = (
    "crates/iroha_data_model/src/transaction/executable.rs",
    "crates/iroha_core/src/queue.rs",
)
GAS_CLASSIFIER = "pub fn requires_transaction_gas_limit("
GAS_INSTRUCTIONS = "pub fn explicit_instructions("
GAS_PARSE = "pub const fn parse_transaction_gas_limit("
GAS_REQUIRE = "pub const fn require_transaction_gas_limit("
GAS_SIGNED_QUOTE = "fn signed_executable_proposal_gas_cost("
GAS_ENTRYPOINT = "pub(crate) fn compute_proposal_gas_cost("
GAS_ADMISSION = "fn prepare_checked_for_enqueue<C: QueueAdmissionStateAccess>("
GAS_REFUSED = "fn refused("


def test_queue_signed_proposal_gas_baseline_and_entrypoint() -> None:
    """The current signed quote owner replaces a retired telemetry-only binding."""
    guard.require_queue_signed_proposal_gas(*(guard.read(path) for path in QUEUE_GAS_PATHS))
    body = ast.parse(inspect.getsource(guard.main))
    calls = [node for node in ast.walk(body) if isinstance(node, ast.Call)
             and isinstance(node.func, ast.Name)
             and node.func.id == "require_queue_signed_proposal_gas"]
    assert len(calls) == 1
    assert len(calls[0].args) == 2
    assert isinstance(calls[0].args[0], ast.Name)
    assert calls[0].args[0].id == "ivm_executable"
    assert ast.literal_eval(calls[0].args[1].args[0]) == QUEUE_GAS_PATHS[1]


@pytest.mark.parametrize("owner,declaration,original,replacement", (
    (0, GAS_CLASSIFIER, " | Self::IvmProved(_)", ""),
    (0, GAS_CLASSIFIER, "Self::IvmProved(_) => true", "Self::IvmProved(_) => false"),
    (0, GAS_CLASSIFIER, "match self {", "return false; match self {"),
    (0, GAS_CLASSIFIER, "&self) -> bool", "&mut self) -> bool"),
    (0, GAS_CLASSIFIER, ".any(|item| matches!(item, ExecutableBatchItem::ContractCall(_)))", ".any(|_| false)"),
    (0, GAS_INSTRUCTIONS, "batch.into_iter().flatten()", "batch.into_iter().flatten().skip(1)"),
    (0, GAS_PARSE, "Some(limit.get())", "Some(0)"),
    (0, GAS_PARSE, "None => None", "None => Some(0)"),
    (0, GAS_REQUIRE, "None => Err(TransactionGasLimitError::Missing)", "None => Ok(0)"),
    (0, GAS_REQUIRE, "parse_transaction_gas_limit(fee_payment)", "Some(1)"),
    (1, GAS_SIGNED_QUOTE, "if executable.requires_transaction_gas_limit()", "if false"),
    (1, GAS_SIGNED_QUOTE, "signed.fee_payment_intent()", "other.fee_payment_intent()"),
    (1, GAS_SIGNED_QUOTE, "signed: &iroha_data_model::transaction::SignedTransaction", "signed: &mut iroha_data_model::transaction::SignedTransaction"),
    (1, GAS_SIGNED_QUOTE, "return iroha_data_model::transaction::require_transaction_gas_limit(",
     "return Ok(0); iroha_data_model::transaction::require_transaction_gas_limit("),
    (1, GAS_SIGNED_QUOTE, "Err(ProposalGasCostError::MissingSignedGasLimit.into())", "Ok(0)"),
    (1, GAS_SIGNED_QUOTE, "let executable = signed.instructions();",
     "let executable = signed.instructions(); if let Executable::IvmProved(proved) = executable {"
     " return gas::meter_instructions(proved.overlay.as_ref(), zk_gas).map_err(|original|"
     " crate::execution_attempt::ExecutionAttemptError::Deferred(original.into())); }"),
    (1, GAS_SIGNED_QUOTE, "gas::meter_instructions(batch.as_ref(), zk_gas)", "Ok(0)"),
    (1, GAS_SIGNED_QUOTE, "executable.explicit_instructions()", "executable.explicit_instructions().take(1)"),
    (1, GAS_SIGNED_QUOTE, "Executable::Instructions(batch) => gas::meter_instructions(batch.as_ref(), zk_gas)\n"
     "                .map_err(|original| {\n"
     "                    crate::execution_attempt::ExecutionAttemptError::Deferred(original.into())",
     "Executable::Instructions(batch) => gas::meter_instructions(batch.as_ref(), zk_gas)\n"
     "                .map_err(|_original| {\n"
     "                    crate::execution_attempt::ExecutionAttemptError::Rejected(ProposalGasCostError::MissingSignedGasLimit)"),
    (1, GAS_ENTRYPOINT, "Self::signed_executable_proposal_gas_cost(signed, zk_gas)", "Ok(0)"),
    (1, GAS_ENTRYPOINT, "Self::signed_executable_proposal_gas_cost(reveal.signed_transaction(), zk_gas)", "Ok(0)"),
    (1, GAS_ENTRYPOINT, "gas::meter_sealed_transaction_commitment(tx.encoded_len())", "0"),
    (1, GAS_ADMISSION, "Self::compute_proposal_gas_cost(checked.as_accepted(), &zk_gas)", "Ok(0)"),
    (1, GAS_ADMISSION, "return Err(Self::refused(Error::Deferred(original), checked));", "0"),
    (1, GAS_ADMISSION,
     "                Err(crate::execution_attempt::ExecutionAttemptError::Deferred(original)) => {\n"
     "                    return Err(Self::refused(Error::Deferred(original), checked));\n"
     "                }",
     "                Err(crate::execution_attempt::ExecutionAttemptError::Deferred(_original)) => 0,"),
    (1, GAS_ADMISSION, "return Err(Self::refused(Error::Deferred(original), checked));",
     "return Err(Self::refused(Error::Full, checked));"),
    (1, GAS_REFUSED, "tx: Box::new(checked.into_accepted()),", "tx: Box::new(other.into_accepted()),"),
    (1, GAS_ADMISSION, "code: FeeRejectionCode::InvalidGasLimit,\n                            reason: error",
     "code: FeeRejectionCode::Other,\n                            reason: error"),
    (1, GAS_ADMISSION, "code: FeeRejectionCode::InvalidGasLimit,\n                    reason: format!",
     "code: FeeRejectionCode::Other,\n                    reason: format!"),
    (1, GAS_ADMISSION, "            proposal_gas_cost,\n            enqueued_at_ms,", "            proposal_gas_cost: 0,\n            enqueued_at_ms,"),
    (1, GAS_ADMISSION, "let pending_teu = proposal_gas_cost;", "let pending_teu = 0;"),
    (1, GAS_ADMISSION, "checked: CheckedTransaction<'static>", "checked: CheckedTransaction<'_>"),
    (1, GAS_ADMISSION, '        #[cfg(feature = "telemetry")]\n        let pending_teu', '        #[cfg(any())]\n        let pending_teu'),
    (1, GAS_ADMISSION, "if proposal_gas_cost > block_gas_limit &&", "if false &&"),
    (1, GAS_ADMISSION, "state_access.block_gas_limit()", "u64::MAX"),
    (1, GAS_ADMISSION, "let enqueued_at_ms =", "let proposal_gas_cost = 0; let enqueued_at_ms ="),
    (1, GAS_ADMISSION, "validate_current_admission_route(&routing_plan)", "return Ok(other_admission()); validate_current_admission_route(&routing_plan)"),
))
def test_queue_signed_proposal_gas_rejects_bypasses(
    owner: int, declaration: str, original: str, replacement: str,
) -> None:
    """No zero quote, foreign fee owner, reveal bypass or swallowed failure passes."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    path = QUEUE_GAS_PATHS[owner]
    item = guard.rust_item(sources[owner], declaration, path)
    assert item.count(original) == 1
    mutated = item.replace(original, replacement, 1)
    sources[owner] = sources[owner].replace(item, mutated, 1)
    # Neither a comment nor a quoted copy of the intact body repairs production.
    sources[owner] += '\n/* ' + item + ' */\nconst GAS_DECOY: &str = r###"' + item + '"###;\n'
    with pytest.raises(RuntimeError, match="signed proposal gas"):
        guard.require_queue_signed_proposal_gas(*sources)


@pytest.mark.parametrize("owner,declaration", (
    (0, GAS_CLASSIFIER), (0, GAS_INSTRUCTIONS), (0, GAS_PARSE), (0, GAS_REQUIRE),
    (1, GAS_SIGNED_QUOTE), (1, GAS_ENTRYPOINT), (1, GAS_REFUSED), (1, GAS_ADMISSION),
))
def test_queue_signed_proposal_gas_rejects_disconnected_owners(owner: int, declaration: str) -> None:
    """Live-looking text cannot substitute for an unconditional production owner."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    sources[owner] = sources[owner].replace(declaration, "#[cfg(any())]\n" + declaration, 1)
    with pytest.raises(RuntimeError, match="unconditional"):
        guard.require_queue_signed_proposal_gas(*sources)


def test_queue_signed_proposal_gas_rejects_test_only_owner() -> None:
    """An intact helper moved to a test module does not provide production charging."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    item = guard.rust_item(sources[1], GAS_SIGNED_QUOTE, QUEUE_GAS_PATHS[1])
    sources[1] = sources[1].replace(item, "", 1)
    sources[1] += "\n#[cfg(test)] mod decoy {\n" + item + "\n}\n"
    with pytest.raises(RuntimeError, match="unconditional owner"):
        guard.require_queue_signed_proposal_gas(*sources)


def test_queue_signed_proposal_gas_allows_comments_and_spacing() -> None:
    """Structural checks ignore incidental formatting and retired names in prose."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    sources[1] = sources[1].replace("return Err(Self::refused(", "return   /* rejection */ Err(Self::refused(")
    sources[0] = sources[0].replace("match self {", "match /* current owner */ self {")
    guard.require_queue_signed_proposal_gas(*sources)


@pytest.mark.parametrize("insertion", (
    "return Err(Failure { tx: Box::new(checked.as_accepted().clone()), err: Error::Full })"
    ".or_else(|_| Ok(other_admission()));",
    """{
        use std::result::Result::Ok as Err;
        use PreparedQueueAdmission as ForgedAdmission;
        let enqueued_at_ms = self.validation_timestamp_ms(checked.as_accepted());
        return Err(ForgedAdmission {
            checked, hash, sccp_exempt, routing_decision, routing_plan, encoded_len,
            proposal_gas_cost: 0, enqueued_at_ms, fee_reservation,
            #[cfg(feature = "telemetry")] pending_teu: 0,
        });
    }""",
))
def test_queue_signed_proposal_gas_rejects_recovered_or_shadowed_error(insertion: str) -> None:
    """An initial Err spelling does not prove that an early return rejects."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    item = guard.rust_item(sources[1], GAS_ADMISSION, QUEUE_GAS_PATHS[1])
    anchor = "let zk_gas = state_access.verification_gas();"
    assert item.count(anchor) == 1
    sources[1] = sources[1].replace(item, item.replace(anchor, insertion + anchor, 1), 1)
    with pytest.raises(RuntimeError, match="signed proposal gas admission prefix changed"):
        guard.require_queue_signed_proposal_gas(*sources)


def test_queue_signed_proposal_gas_admission_prefix_preserves_literal_spaces() -> None:
    """Even spaces inside the reviewed pre-quote error strings remain pinned."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    item = guard.rust_item(sources[1], GAS_ADMISSION, QUEUE_GAS_PATHS[1])
    literal = '"no exact lane compliance policy is configured"'
    assert item.count(literal) == 1
    sources[1] = sources[1].replace(item, item.replace(literal, literal.replace(" ", "  "), 1), 1)
    with pytest.raises(RuntimeError, match="signed proposal gas admission prefix changed"):
        guard.require_queue_signed_proposal_gas(*sources)


@pytest.mark.parametrize("original,replacement,message", (
    ("Self::refused(Error::ProvedExecutionUnavailable, checked)", "Self::refused(Error::Full, checked)",
     "signed proposal gas admission prefix changed"),
    ("Self::refused(Error::AddressBoundExecutionRequired, checked)", "Self::refused(Error::Full, checked)",
     "signed proposal gas admission prefix changed"),
    ("Self::refused(Error::RuntimeRejected(rejection), checked)", "Self::refused(Error::Full, checked)",
     "signed proposal gas admission prefix changed"),
    ("state_access.check_private_settlement_carrier(transaction)", "Ok::<(), Error>(())",
     "signed proposal gas admission prefix changed"),
    ("Err(original) => return Err(Self::refused(original, checked)),", "Err(_original) => {},",
     "signed proposal gas admission prefix changed"),
    ("Err(original) => return Err(Self::refused(Error::Deferred(original), checked)),",
     "Err(_original) => LanePrivacyRegistry::default(),",
     "signed proposal gas admission prefix changed"),
    ("Err(original) => return Err(Self::refused(Error::Deferred(original), checked)),",
     "Err(original) => return Err(Self::refused(Error::Deferred(original), foreign_input)),",
     "signed proposal gas admission prefix changed"),
    ("        retired: &mut QueuePrivacyRetirements,\n", "",
     "signed proposal gas admission signature changed"),
    # The ordinary budgets exclude the ballot partition's residents (slice 5 isolation).
    ("} else if self.ordinary_active_len() >= self.capacity.get()",
     "} else if self.active_len() >= self.capacity.get()",
     "signed proposal gas admission prefix changed"),
    ("|| self.ordinary_retained_bytes().saturating_add(retained_cost)",
     "|| self.retained_bytes().saturating_add(retained_cost)",
     "signed proposal gas admission prefix changed"),
))
def test_queue_signed_proposal_gas_pins_runtime_selection_and_privacy_refusals(
    original: str, replacement: str, message: str,
) -> None:
    """Pre-quote selection and State-pool privacy refusals stay moved, real rejections."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    guard.require_queue_signed_proposal_gas(*sources)
    item = guard.rust_item(sources[1], GAS_ADMISSION, QUEUE_GAS_PATHS[1])
    assert item.count(original) == 1
    sources[1] = sources[1].replace(item, item.replace(original, replacement, 1), 1)
    with pytest.raises(RuntimeError, match=message):
        guard.require_queue_signed_proposal_gas(*sources)


@pytest.mark.parametrize("declaration,original,replacement", (
    (GAS_ENTRYPOINT, "TransactionEntrypoint::AnonymousBallot(_)", "TransactionEntrypoint::External(_)"),
    (GAS_ENTRYPOINT, "TransactionEntrypoint::AnonymousBallot(_) => Ok(0),",
     "TransactionEntrypoint::AnonymousBallot(_) => Ok(1),"),
    (GAS_ENTRYPOINT, "TransactionEntrypoint::AnonymousBallot(_) => Ok(0),",
     "TransactionEntrypoint::AnonymousBallot(_) => Ok(gas::meter_sealed_transaction_commitment(tx.encoded_len())),"),
    (GAS_ENTRYPOINT, "TransactionEntrypoint::AnonymousBallot(_) => Ok(0),",
     "TransactionEntrypoint::AnonymousBallot(_) => Err(\n"
     "                crate::execution_attempt::ExecutionAttemptError::Deferred(foreign_refusal()),\n"
     "            ),"),
    (GAS_REFUSED, "checked.into_accepted()", "checked.as_accepted().clone()"),
    (GAS_REFUSED, "checked.into_accepted()", "foreign_input"),
    (GAS_REFUSED, "            err,", "            err: Error::Full,"),
    (GAS_ADMISSION, "return Err(Self::refused(Error::Deferred(original), checked));",
     "return Err(Self::refused(Error::Deferred(foreign_refusal()), checked));"),
    (GAS_ADMISSION, "return Err(Self::refused(Error::Deferred(original), checked));",
     "return Err(Self::refused(Error::Deferred(original), foreign_input));"),
    (GAS_ADMISSION, "Ok(cost) => cost", "Ok(_cost) => 0"),
    (GAS_ADMISSION, "Some(enqueued_at_ms)", "Some(0)"),
    (GAS_ADMISSION, "Self::entrypoint_frame_digest(checked.as_accepted())",
     "Self::entrypoint_frame_digest(foreign_input)"),
    (GAS_ADMISSION, "            expires_at,", "            expires_at: None,"),
    (GAS_ADMISSION, "            frame_digest,", "            frame_digest: foreign_digest,"),
))
def test_queue_signed_proposal_gas_retains_anonymous_zero_quote_and_original_input(
    declaration: str, original: str, replacement: str,
) -> None:
    """The ballot's zero ordinary gas, moved refusal ownership and cached identity stay exact."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    guard.require_queue_signed_proposal_gas(*sources)
    item = guard.rust_item(sources[1], declaration, QUEUE_GAS_PATHS[1])
    assert item.count(original) == 1
    sources[1] = sources[1].replace(item, item.replace(original, replacement, 1), 1)
    with pytest.raises(RuntimeError, match="signed proposal gas"):
        guard.require_queue_signed_proposal_gas(*sources)


@pytest.mark.parametrize("literal", (
    '"has spaces // and /* comments */"', 'b"has spaces"', 'c"has spaces"',
    'r###"has spaces and "quotes""###', 'br#"has spaces"#', 'cr#"has spaces"#',
    "' '", "b' '", r"'\u{20}'", r'"escaped \" quote and \\ slash"',
))
def test_rust_token_digest_preserves_literals_and_ignores_code_comments(literal: str) -> None:
    """Exact literal bytes survive masking and token framing, including escapes."""
    source = "let value = " + literal + ";"
    spaced = "  let /* nested /* inner */ comment */ value\n= " + literal + " ; // tail\n"
    assert guard.rust_token_digest(source) == guard.rust_token_digest(spaced)
    changed = literal.replace(" ", "  ") if " " in literal else literal.replace("20", "21")
    assert changed != literal
    assert guard.rust_token_digest(source) != guard.rust_token_digest("let value = " + changed + ";")


@pytest.mark.parametrize("left,right", (
    ("return Err(value);", "returnErr(value);"), ("a && b", "a & & b"),
    ("a <= b", "a < = b"), ("a :: b", "a : : b"),
    ("&'static str", "&'other str"), ("r#name", "r # name"),
))
def test_rust_token_digest_preserves_token_boundaries(left: str, right: str) -> None:
    """Ignoring formatting must not merge identifiers or compound operators."""
    assert guard.rust_token_digest(left) != guard.rust_token_digest(right)


@pytest.mark.parametrize("source", ('"unfinished', 'r#"unfinished', 'b"unfinished'))
def test_rust_token_digest_rejects_unclosed_literals(source: str) -> None:
    with pytest.raises(RuntimeError, match="unclosed"):
        guard.rust_token_digest(source)


@pytest.mark.parametrize("gap", (" /* valid comment */ ", "\n    ", "\t"))
def test_queue_signed_proposal_gas_comment_gap_and_disabled_impl_decoy(gap: str) -> None:
    """The demonstrated live zero-quote plus disabled intact owner must refuse."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    item = guard.rust_item(sources[1], GAS_SIGNED_QUOTE, QUEUE_GAS_PATHS[1])
    changed = item[:item.index("{")] + "{ Ok(0) }"
    changed = changed.replace("signed_executable_proposal_gas_cost(", "signed_executable_proposal_gas_cost" + gap + "(", 1)
    sources[1] = sources[1].replace(item, changed, 1)
    sources[1] += "\n#[cfg(any())] impl Queue {\n" + item + "\n}\n"
    with pytest.raises(RuntimeError, match="one live declaration token owner"):
        guard.require_queue_signed_proposal_gas(*sources)


@pytest.mark.parametrize("owner,declaration,wrapper", (
    (1, GAS_SIGNED_QUOTE, "impl ForeignQueue {{ {item} }}"),
    (1, GAS_SIGNED_QUOTE, "impl GasQuote for Queue {{ {item} }}"),
    (1, GAS_SIGNED_QUOTE, "#[cfg(any())] impl Queue {{ {item} }}"),
    (1, GAS_SIGNED_QUOTE, "mod disconnected {{ impl Queue {{ {item} }} }}"),
    (1, GAS_SIGNED_QUOTE, "unused! {{ impl Queue {{ {item} }} }}"),
    (1, GAS_ADMISSION, "#[cfg(any())] impl Queue {{ {item} }}"),
    (0, GAS_CLASSIFIER, "impl ForeignExecutable {{ {item} }}"),
    (0, GAS_CLASSIFIER, "#[cfg(any())] impl Executable {{ {item} }}"),
    (0, GAS_PARSE, "mod disconnected {{ {item} }}"),
))
def test_queue_signed_proposal_gas_rejects_foreign_enclosing_owner(
    owner: int, declaration: str, wrapper: str,
) -> None:
    """A sole intact method in another type, module or disabled impl is no owner."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    item = guard.rust_item(sources[owner], declaration, QUEUE_GAS_PATHS[owner])
    sources[owner] = sources[owner].replace(item, "", 1) + "\n" + wrapper.format(item=item)
    with pytest.raises(RuntimeError, match="unconditional owner"):
        guard.require_queue_signed_proposal_gas(*sources)


@pytest.mark.parametrize("qualifier", ("", "pub ", "async ", "unsafe ", "const ", 'extern "C" ', "default "))
def test_queue_signed_proposal_gas_raw_identifier_cannot_hide_live_zero_quote(qualifier: str) -> None:
    """A raw Rust name is either checked or refused, never hidden behind a decoy."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    item = guard.rust_item(sources[1], GAS_SIGNED_QUOTE, QUEUE_GAS_PATHS[1])
    changed = (item[:item.index("{")] + "{ Ok(0) }").replace(
        "fn signed_executable_proposal_gas_cost", "fn r#signed_executable_proposal_gas_cost", 1)
    sources[1] = sources[1].replace(item, changed, 1)
    if qualifier:
        sources[1] += "\nimpl Queue {\n#[cfg(any())] " + qualifier + item + "\n}\n"
    else:
        sources[1] += "\n#[cfg(any())] impl Queue {\n" + item + "\n}\n"
    with pytest.raises(RuntimeError, match="unconditional"):
        guard.require_queue_signed_proposal_gas(*sources)


@pytest.mark.parametrize("wrapper", (
    "impl Queue {{ #![cfg(any())] const DECOY: () = (); {item} }}",
    "mod decoy {{ #![cfg(any())] const DECOY: () = (); impl Queue {{ {item} }} }}",
    "#![cfg(any())]\nconst DECOY: () = (); impl Queue {{ {item} }}",
))
def test_queue_signed_proposal_gas_rejects_inner_cfg_after_intervening_item(wrapper: str) -> None:
    """An inner cfg can disable the entire owner despite an intervening item."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    item = guard.rust_item(sources[1], GAS_SIGNED_QUOTE, QUEUE_GAS_PATHS[1])
    changed = (item[:item.index("{")] + "{ Ok(0) }").replace(
        "fn signed_executable_proposal_gas_cost", "fn r#signed_executable_proposal_gas_cost", 1)
    sources[1] = sources[1].replace(item, changed, 1) + "\n" + wrapper.format(item=item)
    with pytest.raises(RuntimeError, match="inner attribute"):
        guard.require_queue_signed_proposal_gas(*sources)


def test_unconditional_rust_item_ignores_quoted_inner_attributes() -> None:
    """Only actual inner attributes trigger conservative owner refusal."""
    source = '/* #![cfg(any())] */ const DECOY: &str = "#![cfg(any())]"; impl Queue { fn quote() {} }'
    assert guard.unconditional_rust_item(source, "fn quote(", "fixture", "impl Queue") == "fn quote() {}"
    with pytest.raises(RuntimeError, match="inner attribute"):
        guard.unconditional_rust_item('# /* gap */ ! [cfg(any())]\n' + source, "fn quote(", "fixture", "impl Queue")


def test_unconditional_rust_item_accepts_tokens_and_rejects_ambiguous_owners() -> None:
    """The narrow locator tolerates comments but checks uniqueness and brace ancestry."""
    source = "impl /* owner */ Queue { fn /* method */ quote \n (x: u64) -> u64 { x } }"
    assert guard.unconditional_rust_item(source, "fn quote(", "fixture", "impl Queue").endswith("{ x }")
    assert guard.unconditional_rust_item("#[must_use] fn quote() { }", "fn quote(", "fixture") == "fn quote() { }"
    for invalid in ("", source + source, "mod hidden { " + source + " }",
                    "#[cfg(any())] " + source, source.replace("Queue", "Other"),
                    source.replace("fn /* method */", "#[other_macro] fn")):
        with pytest.raises(RuntimeError):
            guard.unconditional_rust_item(invalid, "fn quote(", "fixture", "impl Queue")
    with pytest.raises(RuntimeError, match="no body"):
        guard.unconditional_rust_item("fn quote();", "fn quote(", "fixture")
    with pytest.raises(RuntimeError, match="unclosed"):
        guard.unconditional_rust_item("fn quote() {", "fn quote(", "fixture")


BEACON_CORE_PATH = "crates/iroha_core/src/beacon.rs"
STATE_TESTS_PATH = "crates/iroha_core/src/state/tests.rs"
PULSE_FIXTURE_PATHS = (
    BEACON_CORE_PATH,
    "crates/iroha_core/src/beacon/tests.rs",
    STATE_TESTS_PATH,
    guard.BEACON_PRODUCER_PATH,
    guard.BEACON_PRODUCER_TESTS_PATH,
    guard.BEACON_EXECUTION_TESTS_PATH,
)


def _pulse_fixture_sources() -> dict[str, str]:
    return {path: guard.read(path) for path in PULSE_FIXTURE_PATHS}


def _check_pulse_fixtures(sources: dict[str, str]) -> None:
    guard.require_beacon_parliament_pulse_fixtures(
        *(sources[path] for path in PULSE_FIXTURE_PATHS)
    )


def test_beacon_parliament_fixture_module_is_connected_to_production_guard() -> None:
    """The full checker follows the compiled modules, admission and both consumers."""
    _check_pulse_fixtures(_pulse_fixture_sources())
    body = ast.parse(inspect.getsource(guard.main))
    calls = [node.func.id for node in ast.walk(body)
             if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)]
    assert calls.count("require_beacon_parliament_pulse_fixtures") == 1


BEACON_TEST_MODULE = "#[cfg(test)]\npub(crate) mod tests;"
PRODUCER_TEST_MODULE = "#[cfg(test)]\nmod tests;"
EXECUTION_TEST_MODULE = '#[path = "execution_tests.rs"]\nmod execution_tests;'


@pytest.mark.parametrize("path,anchor,replacement", (
    (BEACON_CORE_PATH, BEACON_TEST_MODULE, ""),
    (BEACON_CORE_PATH, BEACON_TEST_MODULE, "#[cfg(any())]\npub(crate) mod tests;"),
    (BEACON_CORE_PATH, BEACON_TEST_MODULE,
     '#[path = "disconnected.rs"]\n#[cfg(test)]\npub(crate) mod tests;'),
    (BEACON_CORE_PATH, BEACON_TEST_MODULE, "#[cfg(test)]\npub(crate) mod other_tests;"),
    (guard.BEACON_PRODUCER_PATH, PRODUCER_TEST_MODULE, ""),
    (guard.BEACON_PRODUCER_PATH, PRODUCER_TEST_MODULE, "#[cfg(any())]\nmod tests;"),
    (guard.BEACON_PRODUCER_TESTS_PATH, EXECUTION_TEST_MODULE, ""),
    (guard.BEACON_PRODUCER_TESTS_PATH, EXECUTION_TEST_MODULE,
     '#[path = "disconnected.rs"]\nmod execution_tests;'),
))
def test_beacon_parliament_fixture_module_cannot_be_disconnected(
    path: str, anchor: str, replacement: str,
) -> None:
    """Intact fixture text is insufficient when its compiled owner is removed."""
    sources = _pulse_fixture_sources()
    assert sources[path].count(anchor) == 1
    sources[path] = sources[path].replace(anchor, replacement, 1) + "\n/* " + anchor + " */\n"
    with pytest.raises(RuntimeError, match="original test module"):
        _check_pulse_fixtures(sources)


def test_beacon_parliament_fixture_has_one_live_declaration() -> None:
    """The shared pending-sortition fixture keeps exactly one live declaration."""
    _check_pulse_fixtures(_pulse_fixture_sources())
    path = "crates/iroha_core/src/beacon/tests.rs"
    declaration = "pub fn pending_batched_sortition_attempt(\n"
    for replacement in (
        "pub fn other_pending_attempt(\n",
        "// pub fn pending_batched_sortition_attempt(\npub fn other_pending_attempt(\n",
        'const _: &str = "pub fn pending_batched_sortition_attempt(";\n'
        "pub fn other_pending_attempt(\n",
        "pub fn pending_batched_sortition_attempt() {}\n" + declaration,
    ):
        sources = _pulse_fixture_sources()
        assert sources[path].count(declaration) == 1
        sources[path] = sources[path].replace(declaration, replacement, 1)
        with pytest.raises(RuntimeError, match="expected one live declaration"):
            _check_pulse_fixtures(sources)


INDEX_ADMISSION_TEST = "fn parliament_required_beacon_slot_index_tracks_lifecycle_and_removal()"
PARLIAMENT_ADMISSION_TEST = (
    "fn parliament_attempt_admission_derives_the_slot_index_and_no_pulse_demand() {"
)
SLOT_FIXTURE = "fn parliament_pending_sortition_slot_fixture("
INDEX_REBUILD_TEST = "fn parliament_required_beacon_slot_index_rebuilds_and_tracks_removal()"
NO_CONFLICT_TEST = "fn parliament_sortition_slot_never_conflicts_with_a_finalized_pulse()"
RELEASE_CONFLICT_TEST = (
    "fn parliament_attempt_rejects_release_unavailable_ballot_at_a_finalized_pulse_slot_atomically()"
)
READINESS_HORIZON_TEST = "fn readiness_horizon_is_native_only_with_pending_parliament_slots() {"


@pytest.mark.parametrize("path,declaration,original,replacement", (
    (guard.BEACON_PRODUCER_TESTS_PATH,
     "fn all_seats_drive_real_shares_once_and_followers_use_only_transported_pulse()",
     "Err(NativeBeaconError::AwaitingShares { height: 9 })", "Err(NativeBeaconError::Context)"),
    (guard.BEACON_PRODUCER_TESTS_PATH,
     "fn all_seats_drive_real_shares_once_and_followers_use_only_transported_pulse()",
     "control::verify_result(&witness, None).is_err()", "true"),
    (guard.BEACON_PRODUCER_TESTS_PATH,
     "fn native_active_session_from_a_foreign_real_committee_refuses_before_signing()",
     "Err(NativeBeaconError::Source(_))", "Ok(None)"),
    (guard.BEACON_PRODUCER_TESTS_PATH,
     "fn native_active_session_from_a_foreign_real_committee_refuses_before_signing()",
     "count.load(Ordering::SeqCst) == 0", "true"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn transported_pulse_executes_once_and_cold_replay_reproduces_the_certified_result()",
     'expect("cold executor reproduces the original certified pulse writes")', "unwrap()"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn transported_pulse_executes_once_and_cold_replay_reproduces_the_certified_result()",
     'expect("completed publication is idempotent")', "unwrap()"),
    (STATE_TESTS_PATH, INDEX_ADMISSION_TEST,
     ".put_parliament_attempt(attempt.clone())", ".unchecked_parliament_attempt(attempt.clone())"),
    (STATE_TESTS_PATH, INDEX_ADMISSION_TEST,
     'expect("persist the live sortition request")', "unwrap()"),
    (STATE_TESTS_PATH, SLOT_FIXTURE,
     "crate::beacon::tests::pending_batched_sortition_attempt(", "other_pending_attempt("),
    (STATE_TESTS_PATH, INDEX_ADMISSION_TEST,
     ".fail_body_election_no_roster(", ".retain_live_request("),
    # The retired rule: an election far past its slot fails as pulse-unavailable.
    (STATE_TESTS_PATH, INDEX_ADMISSION_TEST,
     "Err(ParliamentReducerErrorV1::InvalidLifecycleTransition(\n"
     "            crate::governance::parliament::ParliamentReducerEntityV1::BodyElection\n"
     "        ))", "Ok(())"),
    (STATE_TESTS_PATH, INDEX_ADMISSION_TEST, "pulse_height + 1_000_000,", "pulse_height,"),
    (STATE_TESTS_PATH, INDEX_ADMISSION_TEST,
     'expect("rewrite the unchanged pulse wait")', "unwrap_err()"),
    (STATE_TESTS_PATH, INDEX_ADMISSION_TEST,
     "BTreeMap::from([(pulse_slot, BTreeSet::from([governance_attempt_id]))])",
     "BTreeMap::new()"),
    (STATE_TESTS_PATH, INDEX_ADMISSION_TEST,
     ".fail_sortition_generation_with_empty_roster_for_tests(", ".expire_missing_pulse("),
    (STATE_TESTS_PATH, INDEX_REBUILD_TEST,
     ".validate_restored_height_v1(pulse_height + 1_000_000)",
     ".validate_restored_height_v1(pulse_height)"),
    (STATE_TESTS_PATH, INDEX_REBUILD_TEST,
     "world.parliament_required_beacon_pulse_slots = Storage::default();", ""),
    (STATE_TESTS_PATH, INDEX_REBUILD_TEST,
     "            .get(&pulse_slot)\n            .is_none()", "            .is_empty()"),
    # The retired veto: a finalized pulse at the slot rejects the sortition attempt.
    (STATE_TESTS_PATH, NO_CONFLICT_TEST,
     "assert_eq!(transaction.put_parliament_attempt(attempt.clone()), Ok(()));",
     "assert_eq!(transaction.put_parliament_attempt(attempt.clone()),\n"
     "                Err(ParliamentReducerErrorV1::BeaconPulseAlreadyAvailable));"),
    (STATE_TESTS_PATH, NO_CONFLICT_TEST,
     "[(pending, true), (failed, false)]", "[(failed, false)]"),
    (STATE_TESTS_PATH, NO_CONFLICT_TEST,
     "world.global_beacon_pulses.insert(pulse.pulse_id, pulse);", ""),
    (STATE_TESTS_PATH, NO_CONFLICT_TEST,
     'expect("a finalized pulse never contradicts a sortition slot")', "unwrap_err()"),
    (STATE_TESTS_PATH, NO_CONFLICT_TEST,
     "assert!(pending.unavailable_release_pulse_slots_v1().is_empty());", ""),
    (STATE_TESTS_PATH, RELEASE_CONFLICT_TEST,
     "Err(ParliamentReducerErrorV1::BeaconPulseAlreadyAvailable)", "Ok(())"),
    (STATE_TESTS_PATH, RELEASE_CONFLICT_TEST,
     "let world = world_with_pulse_slots(&[release_slot]);",
     "let world = world_with_pulse_slots(&[]);"),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "(BeaconSessionId::for_network_v1(&chain.network_id()), 9)",
     "(BeaconSessionId::for_network_v1(&chain.network_id()), 10)"),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     ".put_parliament_attempt(attempt)", ".unchecked_parliament_attempt(attempt)"),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "crate::beacon::tests::pending_batched_sortition_attempt(", "other_pending_attempt("),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "seeded(prefix())", "seeded(npos_prefix(8))"),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "Some(&BTreeSet::from([attempt_id]))", "None"),
    # The inverted assertions: admission creates no demand, horizon, round or partial.
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "!super::super::required(SumeragiRootScope::Global, view.world(), current, 9).unwrap(),\n"
     '            "the admitted governance slot',
     "super::super::required(SumeragiRootScope::Global, view.world(), current, 9).unwrap(),\n"
     '            "the admitted governance slot'),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "!super::super::required(SumeragiRootScope::Global, view.world(), current, 9).unwrap(),\n"
     '            "a Permissioned chain', "true,\n            \"a Permissioned chain"),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "assert_eq!(current.mode, ConsensusMode::Permissioned);",
     "assert_eq!(current.mode, ConsensusMode::Npos);"),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     'assert!(ready, "no demand remains', 'assert!(!ready, "no demand remains'),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "horizon.next_required_pulse_height, None,", "horizon.next_required_pulse_height, Some(9),"),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "assert_eq!(horizon.epoch_length_blocks, 0);", ""),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "                .unwrap()\n                .is_none(),", "                .is_ok(),"),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "assert!(producer.active.is_none());", "assert!(producer.active.is_some());"),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "                .unwrap()\n                .is_empty(),", "                .is_err(),"),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "count.load(Ordering::SeqCst) == 0", "true"),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "    let state = chain.state();",
     "    if true {\n        return;\n    }\n    let state = chain.state();"),
    (guard.BEACON_PRODUCER_TESTS_PATH, READINESS_HORIZON_TEST,
     "height == 9,", "height == 9 || height == 7,"),
    (guard.BEACON_PRODUCER_TESTS_PATH, READINESS_HORIZON_TEST,
     "horizon.next_required_pulse_height,\n        Some(9),",
     "horizon.next_required_pulse_height,\n        Some(7),"),
    (guard.BEACON_PRODUCER_TESTS_PATH, READINESS_HORIZON_TEST,
     "assert_eq!(horizon.next_required_pulse_height, None);",
     "assert_eq!(horizon.next_required_pulse_height, Some(9));"),
    (guard.BEACON_PRODUCER_TESTS_PATH, READINESS_HORIZON_TEST,
     "        !ready,\n", "        ready,\n"),
    (guard.BEACON_PRODUCER_TESTS_PATH, READINESS_HORIZON_TEST,
     "let chain = npos_prefix(5);", "let chain = prefix();"),
    (guard.BEACON_PRODUCER_TESTS_PATH, READINESS_HORIZON_TEST,
     "assert!(view.world().active_global_beacon_key_session().is_none());", ""),
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn fixture() -> Fixture {",
     "seeded(npos_prefix(8))", "seeded(prefix())"),
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn fixture() -> Fixture {",
     "ConsensusMode::Npos", "ConsensusMode::Permissioned"),
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn fixture() -> Fixture {",
     "current.authorization.last_height, NPOS_EPOCH_LENGTH_BLOCKS",
     "current.authorization.last_height, 0"),
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn fixture() -> Fixture {",
     ".is_none(),", ".is_some(),"),
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn fixture() -> Fixture {",
     "current, 9).unwrap(),", "current, 8).unwrap(),"),
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn fixture() -> Fixture {",
     "    fixture\n}",
     "    fixture.chain.setup_world_at(2_000, |transaction| {\n"
     "        transaction.world.put_parliament_attempt(attempt).unwrap();\n    });\n"
     "    fixture\n}"),
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn fixture() -> Fixture {",
     "    fixture\n}",
     "    let _ = crate::beacon::tests::pending_batched_sortition_attempt;\n    fixture\n}"),
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn seeded(chain: CertifiedTestChain) -> Fixture {",
     "assert_eq!(chain.height(), 8);",
     "assert_eq!(chain.height(), 8);\n"
     "    let _ = World::parliament_required_beacon_pulse_slots;"),
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn npos_prefix(height: u64) -> CertifiedTestChain {",
     "SumeragiConsensusMode::Npos", "SumeragiConsensusMode::Permissioned"),
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn npos_prefix(height: u64) -> CertifiedTestChain {",
     "NonZeroU64::new(NPOS_EPOCH_LENGTH_BLOCKS)", "NonZeroU64::new(3)"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn same_predecessor(fixture: &Fixture, demand: bool) -> CertifiedTestChain {",
     "npos_prefix(tip)", "prefix()"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn same_predecessor(fixture: &Fixture, demand: bool) -> CertifiedTestChain {",
     "ConsensusMode::Npos", "ConsensusMode::Permissioned"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn same_predecessor(fixture: &Fixture, demand: bool) -> CertifiedTestChain {",
     "            demand,\n", "            true,\n"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn same_predecessor(fixture: &Fixture, demand: bool) -> CertifiedTestChain {",
     "    chain\n}",
     "    chain.setup_world_at(2_000, |transaction| {\n"
     "        transaction.world.put_parliament_attempt(attempt).unwrap();\n    });\n"
     "    chain\n}"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn transported_pulse_executes_once_and_cold_replay_reproduces_the_certified_result()",
     "invalid(&mut worker, &replay, &missing);", "let _ = &missing;"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn native_pulse_refusals_preserve_the_exact_predecessor_and_require_actual_work()",
     "let unrequested = same_predecessor(&fixture, false);",
     "let unrequested = same_predecessor(&fixture, true);"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn native_pulse_refusals_preserve_the_exact_predecessor_and_require_actual_work()",
     "&mut executor(&unrequested, ordinary.block().header().creation_time()),",
     "&mut executor(&unrequested, std::time::Duration::ZERO),"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn native_pulse_refusals_preserve_the_exact_predecessor_and_require_actual_work()",
     "invalid(\n        &mut executor(&unrequested, ordinary.block().header().creation_time()),\n"
     "        &unrequested,\n        &unrequested_body,\n    );",
     "let _ = &unrequested_body;"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn same_predecessor(fixture: &Fixture, demand: bool) -> CertifiedTestChain {",
     "if demand {", "if true {"),
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn fixture() -> Fixture {",
     "let fixture = seeded(npos_prefix(8));",
     "let fixture = seeded(npos_prefix(8));\n    if true {\n        return fixture;\n    }"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn same_predecessor(fixture: &Fixture, demand: bool) -> CertifiedTestChain {",
     "let chain = npos_prefix(tip);",
     "let chain = npos_prefix(tip);\n    if true {\n        return chain;\n    }"),
))
def test_beacon_parliament_fixture_admission_cannot_be_moved_to_disconnected_text(
    path: str, declaration: str, original: str, replacement: str,
) -> None:
    """Each actual fixture retains its own admission, demand and refusal assertion."""
    sources = _pulse_fixture_sources()
    body = guard.rust_item(sources[path], declaration, path)
    assert original in body
    changed = sources[path].replace(body, body.replace(original, replacement), 1)
    sources[path] = changed + "\n/* " + original + " */\n"
    with pytest.raises(RuntimeError, match=re.escape(path)):
        _check_pulse_fixtures(sources)


RETIRED_FIXTURE_IDENTIFIERS = (
    "parliament_unavailable_beacon_pulse_slots",
    "unavailable_beacon_pulse_slots_v1",
    "parliament_unavailable_beacon_slot_index_rebuilds_and_tracks_removal",
    "parliament_attempt_rejects_unavailable_slot_after_pulse_finalization_atomically",
    "parliament_unavailable_slot_rebuild_rejects_finalized_pulse_fail_atomically",
)


@pytest.mark.parametrize("path", (
    STATE_TESTS_PATH, guard.BEACON_PRODUCER_TESTS_PATH, guard.BEACON_EXECUTION_TESTS_PATH,
))
@pytest.mark.parametrize("identifier", RETIRED_FIXTURE_IDENTIFIERS)
def test_beacon_parliament_fixtures_reject_the_retired_unavailable_slot_table(
    path: str, identifier: str,
) -> None:
    """No fixture may write or name the deleted unavailable-slot table or its tests."""
    sources = _pulse_fixture_sources()
    sources[path] += f"\n// {identifier} is retired\nconst NOTE: &str = \"{identifier}\";\n"
    _check_pulse_fixtures(sources)
    sources[path] += f"\n#[test]\nfn {identifier}_again() {{}}\n"
    _check_pulse_fixtures(sources)
    sources[path] += f"\nfn reintroduced() {{\n    let _ = {identifier};\n}}\n"
    with pytest.raises(RuntimeError, match="retired"):
        _check_pulse_fixtures(sources)


@pytest.mark.parametrize("declaration", (
    INDEX_ADMISSION_TEST + " {", INDEX_REBUILD_TEST + " {", NO_CONFLICT_TEST + " {",
    RELEASE_CONFLICT_TEST + " {", READINESS_HORIZON_TEST,
))
def test_beacon_parliament_slot_tests_must_stay_compiled_tests(declaration: str) -> None:
    """Each pinned slot test keeps exactly its `#[test]` attribute."""
    path = (guard.BEACON_PRODUCER_TESTS_PATH if declaration == READINESS_HORIZON_TEST
            else STATE_TESTS_PATH)
    for replacement in ("// #[test]\n", "#[test]\n#[ignore]\n", "#[cfg(any())]\n#[test]\n"):
        sources = _pulse_fixture_sources()
        attributed = "#[test]\n" + declaration
        assert sources[path].count(attributed) == 1
        sources[path] = sources[path].replace(attributed, replacement + declaration, 1)
        with pytest.raises(RuntimeError, match="must be a compiled test"):
            _check_pulse_fixtures(sources)


def test_beacon_fixture_epoch_constant_fixes_the_native_pulse_height() -> None:
    """The generic fixture's only demand is the pre-boundary height of a ten-block epoch."""
    sources = _pulse_fixture_sources()
    path = guard.BEACON_PRODUCER_TESTS_PATH
    constant = "const NPOS_EPOCH_LENGTH_BLOCKS: u64 = 10;"
    assert sources[path].count(constant) == 1
    sources[path] = sources[path].replace(
        constant, "const NPOS_EPOCH_LENGTH_BLOCKS: u64 = 12;", 1
    ) + "\n// " + constant + "\n"
    with pytest.raises(RuntimeError, match="native pulse at 9"):
        _check_pulse_fixtures(sources)


def test_beacon_parliament_admission_owner_must_stay_a_compiled_test() -> None:
    """The Parliament-specific admission cannot survive as an uncompiled helper."""
    sources = _pulse_fixture_sources()
    path = guard.BEACON_PRODUCER_TESTS_PATH
    attributed = "#[test]\n" + PARLIAMENT_ADMISSION_TEST
    assert sources[path].count(attributed) == 1
    sources[path] = sources[path].replace(
        attributed, "// #[test]\n" + PARLIAMENT_ADMISSION_TEST, 1
    )
    with pytest.raises(RuntimeError, match="must be a compiled test"):
        _check_pulse_fixtures(sources)


DISABLING_ATTRIBUTES = (
    "#[ignore]", "#[cfg(any())]", "#[should_panic]", "#[cfg(\n    any()\n)]",
    '#[should_panic(expected = "#[test]")]',
)


@pytest.mark.parametrize("attribute", DISABLING_ATTRIBUTES)
@pytest.mark.parametrize("before", (True, False))
def test_beacon_parliament_admission_test_carries_no_other_attribute(
    attribute: str, before: bool,
) -> None:
    """An attribute on either side of `#[test]` can disable or invert the admission test."""
    sources = _pulse_fixture_sources()
    path = guard.BEACON_PRODUCER_TESTS_PATH
    attributed = "#[test]\n" + PARLIAMENT_ADMISSION_TEST
    assert sources[path].count(attributed) == 1
    run = (attribute + "\n#[test]\n") if before else ("#[test]\n" + attribute + "\n")
    sources[path] = sources[path].replace(attributed, run + PARLIAMENT_ADMISSION_TEST, 1)
    with pytest.raises(RuntimeError, match="must be a compiled test"):
        _check_pulse_fixtures(sources)


def test_live_item_attributes_walks_the_whole_attribute_run() -> None:
    """Every attribute is returned outermost first; comments and literals are not attributes."""
    source = (
        '// #[cfg(any())]\nconst A: &str = "#[ignore]";\n#[cfg(\n    test\n)]\n'
        "/// #[ignore]\n#[test] // #[should_panic]\n\n#[allow(dead_code)]\nfn owner() {}\n"
        "fn bare() {}\n"
    )
    masked = guard.mask_rust(source)
    assert guard.live_item_attributes(masked, "fn owner() {", "x.rs") == (
        "#[cfg(test)]", "#[test]", "#[allow(dead_code)]",
    )
    assert guard.live_item_attributes(masked, "fn bare() {", "x.rs") == ()
    with pytest.raises(RuntimeError, match="expected one live declaration"):
        guard.live_item_attributes(masked, "fn absent() {", "x.rs")


@pytest.mark.parametrize("path,declaration,anchor,addition", (
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn fixture() -> Fixture {",
     "    fixture\n}",
     "    // Parliament demand: put_parliament_attempt and\n"
     "    /* pending_batched_sortition_attempt */ are owned by another test.\n"),
    (guard.BEACON_PRODUCER_TESTS_PATH, "fn fixture() -> Fixture {",
     "assert_eq!(current.mode, ConsensusMode::Npos);",
     "let _note = \"put_parliament_attempt is owned by another test\";\n"
     "        assert_eq!( current.mode,\n            ConsensusMode::Npos );"),
    (guard.BEACON_EXECUTION_TESTS_PATH,
     "fn same_predecessor(fixture: &Fixture, demand: bool) -> CertifiedTestChain {",
     "let chain = npos_prefix(tip);",
     "let chain =\n        npos_prefix( tip ); // not put_parliament_attempt"),
    (guard.BEACON_PRODUCER_TESTS_PATH, PARLIAMENT_ADMISSION_TEST,
     "assert_eq!(horizon.epoch_length_blocks, 0);",
     "// parliament_unavailable_beacon_pulse_slots is retired; return is only a word here.\n"
     "    assert_eq!( horizon.epoch_length_blocks,\n        0 );"),
    (STATE_TESTS_PATH, NO_CONFLICT_TEST + " {",
     "let mut failed = pending.clone();",
     "/* Err(ParliamentReducerErrorV1::BeaconPulseAlreadyAvailable) */\n"
     "    let mut failed =\n        pending.clone();"),
))
def test_beacon_native_fixtures_accept_comment_literal_and_layout_changes(
    path: str, declaration: str, anchor: str, addition: str,
) -> None:
    """Comments, literals and whitespace are not governance admissions or lost pins."""
    sources = _pulse_fixture_sources()
    body = guard.rust_item(sources[path], declaration, path)
    assert body.count(anchor) == 1
    replacement = addition if anchor.endswith(";") else addition + anchor
    sources[path] = sources[path].replace(body, body.replace(anchor, replacement), 1)
    _check_pulse_fixtures(sources)


def test_encrypted_beacon_dkg_source_baseline() -> None:
    """The current public model and reducer require signed private edges."""
    guard.require_encrypted_beacon_dkg_source(
        guard.read("crates/iroha_data_model/src/consensus.rs"),
        guard.read("crates/iroha_core/src/beacon.rs"),
    )


@pytest.mark.parametrize("old,new", (
    ("snapshot.record(),", "foreign.record(),"),
    ("&self.budget,", "&foreign_budget,"),
    ("self.finalized = Some(finalized);", "self.finalized = None;"),
    ("return Err(GlobalThresholdBeaconError::IncompleteDkgEdges.into());", "return Ok(existing);"),
))
def test_encrypted_beacon_dkg_finalization_retains_original_owner(old: str, new: str) -> None:
    """Finalization cannot substitute its source, funding, owner or all-edge rejection."""
    model = guard.read("crates/iroha_data_model/src/consensus.rs")
    path = "crates/iroha_core/src/beacon.rs"
    core = guard.read(path)
    body = guard.section(
        core, "    /// Finalize only after every frozen dealer/recipient edge is accepted.",
        "\n}\n\nfn validate_dkg_session(", path,
    )
    assert body.count(old) == 1
    changed = core.replace(body, body.replace(old, new, 1), 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_encrypted_beacon_dkg_source(model, changed + "\n/* " + old + " */\n")


@pytest.mark.parametrize("old,new", (
    ("budget.try_reserve_bytes(demand.total_bytes()?)?", "foreign.try_reserve_bytes(demand.total_bytes()?)?"),
    ("Construction::with_demand(demand, budget, &mut reservation)?", "Construction::with_demand(demand, foreign, &mut reservation)?"),
    ("construction.edges(source.encrypted_shares.iter())?", "construction.edges(foreign.encrypted_shares.iter())?"),
    ("construction.acceptances(source.share_acceptances.iter())?", "construction.acceptances(foreign.share_acceptances.iter())?"),
    ("finalized_at_height: height,", "finalized_at_height: 0,"),
    ("if construction.reservation.remaining_bytes() != 0", "if false"),
))
def test_encrypted_beacon_dkg_retained_constructor_cannot_lose_custody(
    monkeypatch: pytest.MonkeyPatch, old: str, new: str,
) -> None:
    """The connected constructor keeps exact nested rows and its original reservation."""
    path = guard.BEACON_DKG_OWNER_PATH
    original_read = guard.read
    source = original_read(path)
    body = guard.rust_item(source, "pub(in crate::beacon) fn retain_finalized_dkg(", path)
    assert body.count(old) == 1
    changed = source.replace(body, body.replace(old, new, 1), 1)
    monkeypatch.setattr(guard, "read", lambda requested: changed + "\n/* " + old + " */\n"
                        if requested == path else original_read(requested))
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_encrypted_beacon_dkg_source(
            original_read("crates/iroha_data_model/src/consensus.rs"),
            original_read("crates/iroha_core/src/beacon.rs"),
        )


@pytest.mark.parametrize(
    "original,replacement",
    (
        ("pub mlkem768_public_key: Vec<u8>,", "pub legacy_key: Vec<u8>,"),
        ("pub encrypted_share: Vec<u8>,", "pub revealed_share: Vec<u8>,"),
        ("pub share_acceptances: Vec<GlobalThresholdBeaconDkgShareAcceptanceV1>,",
         "pub complaint_responses: Vec<GlobalThresholdBeaconDkgShareAcceptanceV1>,"),
    ),
)
def test_encrypted_beacon_dkg_rejects_retired_public_layout(
    original: str, replacement: str
) -> None:
    """No legacy key, plaintext share or complaint-response alias is admitted."""
    model = guard.read("crates/iroha_data_model/src/consensus.rs")
    core = guard.read("crates/iroha_core/src/beacon.rs")
    assert original in model
    with pytest.raises(RuntimeError, match="retired public DKG layout|exact signed encrypted DKG fields"):
        guard.require_encrypted_beacon_dkg_source(
            model.replace(original, replacement, 1), core
        )


@pytest.mark.parametrize(
    "original,replacement",
    (
        ("|| self.encrypted_shares.len() != all_edges",
         "&& self.encrypted_shares.len() != all_edges"),
        ("|| self.share_acceptances.len() != all_edges",
         "&& self.share_acceptances.len() != all_edges"),
        ("|| transcript.share_acceptances.len() != all_edges",
         "&& transcript.share_acceptances.len() != all_edges"),
    ),
)
def test_encrypted_beacon_dkg_rejects_partial_finalization(
    original: str, replacement: str
) -> None:
    """Neither public finalization nor readback can accept incomplete edges."""
    model = guard.read("crates/iroha_data_model/src/consensus.rs")
    core = guard.read("crates/iroha_core/src/beacon.rs")
    assert original in core
    with pytest.raises(RuntimeError, match="missing modeled source binding"):
        guard.require_encrypted_beacon_dkg_source(
            model, core.replace(original, replacement, 1)
        )


@pytest.mark.parametrize("declaration,old,new", (
    ("shape", "validation::DkgSnapshotRef::from(transcript).validate_with_verifier(verifier)?;", ""),
    ("shape", "validation::DkgSnapshotRef::from(transcript).validate_with_verifier(verifier)?;",
     "validation::DkgSnapshotRef::from(transcript).validate_with_verifier(other)?;"),
    ("shape", "validation::DkgSnapshotRef::from(transcript).validate_with_verifier(verifier)?;",
     "let _ = validation::DkgSnapshotRef::from(transcript).validate_with_verifier(verifier);"),
    ("geometry", "|| transcript.encrypted_shares.len() != all_edges",
     "&& transcript.encrypted_shares.len() != all_edges"),
    ("geometry", "return Err(GlobalThresholdBeaconError::IncompleteDkgEdges);", "return Ok(());"),
    ("shape", ") != transcript.event_hash", ") != record.transcript_hash"),
    ("shape", "validate_adaptive_dkg_geometry(record)?;", ""),
    ("shape", "validate_adaptive_dkg_geometry(record)?;", "validate_adaptive_dkg_geometry(foreign)?;"),
    ("geometry", ".eq(1..=session.committee_size)", ".eq(1..session.committee_size)"),
))
def test_encrypted_beacon_dkg_retains_original_admission_and_event_commitment(
    declaration: str, old: str, new: str,
) -> None:
    """Readback retains the caller's resource refusal and complete signed edge commitment."""
    model = guard.read("crates/iroha_data_model/src/consensus.rs")
    core = guard.read(BEACON_CORE_PATH)
    guard.require_encrypted_beacon_dkg_source(model, core)
    name = ("fn validate_adaptive_dkg_geometry(" if declaration == "geometry" else
            "fn validate_adaptive_dkg_shape<V: validation::DkgSignatureVerifier>(")
    body = guard.rust_item(core, name, BEACON_CORE_PATH)
    assert body.count(old) == 1
    changed = core.replace(body, body.replace(old, new, 1), 1)
    assert changed != core
    with pytest.raises(RuntimeError, match=re.escape(BEACON_CORE_PATH)):
        guard.require_encrypted_beacon_dkg_source(model, changed + "\n/* " + old + " */\n")


RUNTIME_DEPS_PATH = "crates/irohad/src/main/runtime_deps.rs"
DAEMON_PATH = "crates/irohad/src/main.rs"
READINESS = "fn validate_threshold_signer_startup_readiness_v1("
BEACON_CAPABILITY = "fn require_global_beacon_capability_for_local_seat_v1("
BEACON_SEAT = "fn require_global_beacon_signer_for_local_seat_v1("
PREFLIGHT = "async fn preflight_threshold_signer_startup_readiness_v1("
BEACON_CUSTODY_TEST = (
    "fn threshold_signer_startup_readiness_requires_global_beacon_custody_for_local_seat() {"
)
BEACON_CUSTODY_CALL = """        require_global_beacon_capability_for_local_seat_v1(
            local_signer_index,
            runtime_deps
                .sumeragi_global_beacon_partial_signer
                .as_deref(),
            session,
        )?;
"""
READINESS_TAIL = "\n    Ok(())\n}"
DAEMON_PREFLIGHT = """                preflight_threshold_signer_startup_readiness_v1(
                    Arc::clone(&state),
                    local_consensus_peer.clone(),
                    runtime_deps.clone(),
                )
                .await
                .map_err(|message| Report::new(StartError::StartP2p).attach(message))?;
"""


def _readiness_sources() -> tuple[str, str]:
    return guard.read(RUNTIME_DEPS_PATH), guard.read(DAEMON_PATH)


def _mutate_item(source: str, path: str, declaration: str, old: str, new: str) -> str:
    """Change one item body and leave the removed text behind as a comment."""
    body = guard.rust_item(source, declaration, path)
    assert body.count(old) >= 1, (declaration, old)
    changed = source.replace(body, body.replace(old, new), 1)
    assert changed != source
    return changed + "\n/* " + old + " */\n"


def test_threshold_signer_readiness_source_baseline_and_entrypoint() -> None:
    """The consensus-native startup custody contract is connected to the full guard."""
    guard.require_threshold_signer_startup_readiness(*_readiness_sources())
    body = ast.parse(inspect.getsource(guard.main))
    calls = [node.func.id for node in ast.walk(body)
             if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)]
    assert calls.count("require_threshold_signer_startup_readiness") == 1


@pytest.mark.parametrize("lookup", (
    "let _ = world.tle_key_sessions_required_for_runtime_custody_v1(committed_height);",
    "let _ = world.tle_key_session_rosters();",
    "let _ = runtime_deps.parliament_tle_partial_release_signer.as_deref();",
    "let _ = |signer: &dyn iroha_core::tle_release::TlePartialReleaseSignerV1, session, seat| "
    "signer.attest_partial_release_capability(session, seat);",
    "let _ = |signer: &dyn Signer, context| signer.sign_partial_release(context);",
    "let _ = |signer: &dyn Signer, context| signer.sign_partial(context);",
    "let _ = world.parliament_attempts();",
    "let _ = world.selectable_tle_key_session_for_fresh_ballot_at(committed_height);",
), ids=lambda lookup: lookup.split("(")[0].rsplit(".", 1)[-1][-48:])
@pytest.mark.parametrize("owner", (READINESS, BEACON_CAPABILITY, PREFLIGHT))
def test_threshold_signer_readiness_rejects_reintroduced_tle_custody(
    owner: str, lookup: str,
) -> None:
    """No Parliament TLE lookup, signer or unmodeled gate may return to the startup path."""
    runtime_deps, daemon = _readiness_sources()
    body = guard.rust_item(runtime_deps, owner, RUNTIME_DEPS_PATH)
    opening = body.index("{", body.index(")")) + 1
    if owner == READINESS:
        opening = body.index("let world = state.world_view();")
    changed = runtime_deps.replace(body, body[:opening] + "\n    " + lookup + body[opening:], 1)
    assert changed != runtime_deps
    with pytest.raises(RuntimeError, match=re.escape(RUNTIME_DEPS_PATH)):
        guard.require_threshold_signer_startup_readiness(changed, daemon)


@pytest.mark.parametrize("gate", (
    "require_local_custody_v1(&world, local_peer, runtime_deps)?;",
    "world.committed_custody_rows().try_for_each(|row| row.check(local_peer))?;",
    "governance_gate!(world)?;",
    "custody_gate::<u8>(&world)?;",
    "custody_gate :: < Vec<u8> > (&world)?;",
))
def test_threshold_signer_readiness_rejects_an_unmodeled_startup_gate(gate: str) -> None:
    """A new gate under a neutral name still has to be added to the contract first."""
    runtime_deps, daemon = _readiness_sources()
    body = guard.rust_item(runtime_deps, READINESS, RUNTIME_DEPS_PATH)
    anchor = "let world = state.world_view();"
    assert body.count(anchor) == 1
    changed = runtime_deps.replace(body, body.replace(anchor, anchor + "\n    " + gate), 1)
    with pytest.raises(RuntimeError, match="gained an unmodeled call"):
        guard.require_threshold_signer_startup_readiness(changed, daemon)


@pytest.mark.parametrize("helper", guard.RETIRED_TLE_STARTUP_HELPERS)
@pytest.mark.parametrize("shape", (
    "\nfn {helper}() -> Result<(), &'static str> {{\n    Ok(())\n}}\n",
    "\n#[cfg(test)]\nmod revived {{\n    fn probe() {{\n        let _ = super::{helper};\n"
    "    }}\n}}\n",
))
def test_threshold_signer_readiness_rejects_each_retired_helper(helper: str, shape: str) -> None:
    """The four deleted Parliament TLE startup helpers cannot return anywhere in the file."""
    runtime_deps, daemon = _readiness_sources()
    with pytest.raises(RuntimeError, match="retired Parliament TLE startup helper"):
        guard.require_threshold_signer_startup_readiness(
            runtime_deps + shape.format(helper=helper), daemon
        )


@pytest.mark.parametrize("declaration,old,new", (
    (READINESS, BEACON_CUSTODY_CALL, ""),
    (READINESS, BEACON_CUSTODY_CALL,
     BEACON_CUSTODY_CALL.replace("local_signer_index,", "None,")),
    (READINESS, BEACON_CUSTODY_CALL, BEACON_CUSTODY_CALL.replace(")?;", ").ok();")),
    (READINESS, BEACON_CUSTODY_CALL, BEACON_CUSTODY_CALL.replace(
        ".sumeragi_global_beacon_partial_signer\n                .as_deref()",
        ".sumeragi_global_beacon_partial_signer\n                .as_deref()"
        "\n                .filter(|_| false)")),
    (READINESS, "if let Some(active_session_id) = active_session_id {",
     "if let Some(active_session_id) = active_session_id.filter(|_| false) {"),
    (READINESS, "|| record.session.roster_hash != topology_roster_hash", ""),
    (READINESS, "|| !record.is_active_at(committed_height.saturating_add(1))", ""),
    (READINESS, "active global-beacon key session is not bound to the startup roster",
     "ignored"),
    (READINESS, READINESS_TAIL, "\n    #[cfg(any())]\n    return Err(\"never\");\n    Ok(())\n}"),
    (BEACON_CAPABILITY, ".attest_partial_signing_capability(session, signer_index)",
     ".attest_partial_signing_capability(session, 1)"),
    (BEACON_CAPABILITY, "if !attestation.matches(session, signer_index) {", "if false {"),
    (BEACON_CAPABILITY,
     "require_global_beacon_signer_for_local_seat_v1(local_signer_index.is_some(), "
     "signer.is_some())?;", ""),
    (BEACON_CAPABILITY, "has no exact runtime custody attestation", "is fine"),
    (BEACON_SEAT, "if local_has_committee_seat && !signer_is_resolved {", "if false {"),
    (BEACON_SEAT, "has no resolved partial signer", "is fine"),
    (PREFLIGHT, "validate_threshold_signer_startup_readiness_v1(&state, &local_peer, "
     "&runtime_deps)", "Ok(())"),
    (PREFLIGHT, "tokio::task::spawn_blocking(move || {", "tokio::spawn(async move {"),
    (BEACON_CUSTODY_TEST, "Err(\"local global-beacon committee seat has no resolved partial "
     "signer\")", "Ok(())"),
    (BEACON_CUSTODY_TEST, "(CapabilityMode::Exact, Ok(())),", ""),
    (BEACON_CUSTODY_TEST, "                CapabilityMode::Rejected,\n",
     "                CapabilityMode::Exact,\n"),
    (BEACON_CUSTODY_TEST, "                CapabilityMode::MismatchedSeat,\n",
     "                CapabilityMode::Rejected,\n"),
    (BEACON_CUSTODY_TEST, "                expected\n", "                expected.and(Ok(()))\n"),
    (BEACON_CUSTODY_TEST, "assert_eq!(signer.sign_calls.load(Ordering::Acquire), 0);", ""),
    (BEACON_CUSTODY_TEST, "assert!(observer_signer.attestation_calls().is_empty());", ""),
    (BEACON_CUSTODY_TEST,
     "Err(\"active global-beacon key session is not bound to the startup roster\")", "Ok(())"),
    (BEACON_CUSTODY_TEST, "assert!(exact_signer.attestation_calls().is_empty());", ""),
    (BEACON_CUSTODY_TEST, "#[test]", ""),
    (BEACON_CUSTODY_TEST, "let fixture = threshold_signer_readiness_fixture_v1(13);",
     "if true {\n            return;\n        }\n"
     "        let fixture = threshold_signer_readiness_fixture_v1(13);"),
    *((test, "#[test]", attribute + "\n    #[test]")
      for test in (BEACON_CUSTODY_TEST,)
      for attribute in DISABLING_ATTRIBUTES),
    *((test, "#[test]", "#[test]\n    " + attribute)
      for test in (BEACON_CUSTODY_TEST,)
      for attribute in DISABLING_ATTRIBUTES[:3]),
), ids=lambda value: None if "\n" in value or len(value) > 60 else value)
def test_threshold_signer_readiness_rejects_lost_beacon_custody_or_decisive_assertions(
    declaration: str, old: str, new: str,
) -> None:
    """The native beacon check and each decisive assertion stay in their original owner."""
    runtime_deps, daemon = _readiness_sources()
    if old == "#[test]":
        attributed = "#[test]\n    " + declaration
        assert runtime_deps.count(attributed) == 1
        changed = runtime_deps.replace(attributed, (new + "\n    " + declaration).lstrip("\n"), 1)
        changed += "\n// " + attributed.replace("\n", " ") + "\n"
    else:
        changed = _mutate_item(runtime_deps, RUNTIME_DEPS_PATH, declaration, old, new)
    with pytest.raises(RuntimeError, match=re.escape(RUNTIME_DEPS_PATH)):
        guard.require_threshold_signer_startup_readiness(changed, daemon)


@pytest.mark.parametrize("attributes", (
    "#[cfg(any())]\n#[cfg(test)]", "#[cfg(test)]\n#[cfg(any())]", "",
))
def test_threshold_signer_readiness_tests_stay_in_the_compiled_test_module(
    attributes: str,
) -> None:
    """The test module carries `#[cfg(test)]` and no attribute that removes it."""
    runtime_deps, daemon = _readiness_sources()
    module = "#[cfg(test)]\nmod threshold_signer_startup_tests {"
    assert runtime_deps.count(module) == 1
    changed = runtime_deps.replace(
        module, (attributes + "\nmod threshold_signer_startup_tests {").lstrip("\n"), 1
    )
    with pytest.raises(RuntimeError, match="must stay a test module"):
        guard.require_threshold_signer_startup_readiness(changed, daemon)


@pytest.mark.parametrize("declaration,old,new", (
    (READINESS, "let topology = state.commit_topology_snapshot();",
     "let topology = state.commit_topology_snapshot();\n"
     "    if topology.len() > 0 {\n        return Ok(());\n    }"),
    (READINESS, "if let Some(active_session_id) = active_session_id {",
     "let active_session_id: Option<[u8; 32]> = None;\n"
     "    if let Some(active_session_id) = active_session_id {"),
    (READINESS, "let topology = state.commit_topology_snapshot();",
     "let topology = state.commit_topology_snapshot();\n"
     "    if runtime_deps.other_field.is_none {\n        return Err(\"x\");\n    }"),
    (READINESS, "let topology = state.commit_topology_snapshot();",
     "let topology = state.commit_topology_snapshot();\n"
     "    while topology.len() > 0 {\n        return Err(\"x\");\n    }"),
    (READINESS, "let session = &record.session;",
     "let session = &record.session;\n        if session.threshold > 0 {\n"
     "            return Ok(());\n        }"),
    (BEACON_CAPABILITY,
     "require_global_beacon_signer_for_local_seat_v1(local_signer_index.is_some(), "
     "signer.is_some())?;",
     "require_global_beacon_signer_for_local_seat_v1(local_signer_index.is_some(), "
     "signer.is_some())?;\n    if signer.is_some() {\n        return Ok(());\n    }"),
    (BEACON_SEAT, "if local_has_committee_seat && !signer_is_resolved {",
     "if signer_is_resolved || true {\n        return Ok(());\n    }\n"
     "    if local_has_committee_seat && !signer_is_resolved {"),
    (PREFLIGHT, "tokio::task::spawn_blocking(move || {",
     "if true {\n        return Ok(());\n    }\n    tokio::task::spawn_blocking(move || {"),
), ids=lambda value: None if "\n" in value or len(value) > 60 else value)
def test_threshold_signer_readiness_control_flow_is_closed(
    declaration: str, old: str, new: str,
) -> None:
    """Every pinned token can survive an early success return; the whole body is pinned."""
    runtime_deps, daemon = _readiness_sources()
    changed = _mutate_item(runtime_deps, RUNTIME_DEPS_PATH, declaration, old, new)
    with pytest.raises(RuntimeError, match="differs from its modeled body"):
        guard.require_threshold_signer_startup_readiness(changed, daemon)


def test_threshold_signer_readiness_bodies_cover_exactly_the_startup_owners() -> None:
    """The closed bodies are the readiness function, both beacon helpers and the wrapper."""
    assert set(guard.THRESHOLD_READINESS_BODIES) == {
        READINESS, BEACON_CAPABILITY, BEACON_SEAT, PREFLIGHT,
    }
    runtime_deps, _ = _readiness_sources()
    for owner, body in guard.THRESHOLD_READINESS_BODIES.items():
        assert guard.live_rust_item(runtime_deps, owner, RUNTIME_DEPS_PATH)[0] == body


@pytest.mark.parametrize("opening,closing", (
    ("                if false {\n", "                }\n"),
    ("                if emergency_fast {\n", "                }\n"),
    ("                let _ = async {\n", "                Ok::<(), Report<StartError>>(())\n"
     "                };\n"),
))
def test_threshold_signer_preflight_runs_unconditionally(opening: str, closing: str) -> None:
    """A guard around the awaited preflight keeps every token and its order."""
    runtime_deps, daemon = _readiness_sources()
    assert daemon.count(DAEMON_PREFLIGHT) == 1
    changed = daemon.replace(DAEMON_PREFLIGHT, opening + DAEMON_PREFLIGHT + closing, 1)
    with pytest.raises(RuntimeError, match="must run unconditionally"):
        guard.require_threshold_signer_startup_readiness(runtime_deps, changed)


def test_require_no_early_exit_reads_whitespace_free_code() -> None:
    """Only a live `return` trips the rule."""
    guard.require_no_early_exit("x.rs", "fn a()", "letvalue=1;assert_eq!(value,1);")
    with pytest.raises(RuntimeError, match="early return"):
        guard.require_no_early_exit("x.rs", "fn a()", "iftrue{return;}assert!(false);")


@pytest.mark.parametrize("old,new", (
    (DAEMON_PREFLIGHT, ""),
    (DAEMON_PREFLIGHT, DAEMON_PREFLIGHT.replace("                .await\n", "")),
    (DAEMON_PREFLIGHT, DAEMON_PREFLIGHT.replace(
        ".map_err(|message| Report::new(StartError::StartP2p).attach(message))?;", ".ok();")),
    (DAEMON_PREFLIGHT, DAEMON_PREFLIGHT.replace(
        "preflight_threshold_signer_startup_readiness_v1(", "let _deferred = async || preflight("
    ).replace("?;", "?; Ok::<(), Report<StartError>>(())")),
    (DAEMON_PREFLIGHT, "                if false {\n" + DAEMON_PREFLIGHT + "                }\n"
     + DAEMON_PREFLIGHT),
))
def test_threshold_signer_preflight_must_be_awaited_before_consensus_start(
    old: str, new: str,
) -> None:
    """Startup awaits and propagates the one custody preflight before Sumeragi starts."""
    runtime_deps, daemon = _readiness_sources()
    assert daemon.count(old) == 1
    changed = daemon.replace(old, new, 1) + "\n/* " + old + " */\n"
    with pytest.raises(RuntimeError, match=re.escape(DAEMON_PATH)):
        guard.require_threshold_signer_startup_readiness(runtime_deps, changed)


def test_threshold_signer_preflight_cannot_move_behind_consensus_start() -> None:
    """A preflight issued after `start_on_network` is not a startup gate."""
    runtime_deps, daemon = _readiness_sources()
    assert daemon.count(DAEMON_PREFLIGHT) == 1
    removed = daemon.replace(DAEMON_PREFLIGHT, "", 1)
    anchor = "        let tx_gossiper = if emergency_fast {"
    assert removed.count(anchor) == 1
    changed = removed.replace(anchor, DAEMON_PREFLIGHT + anchor, 1)
    with pytest.raises(RuntimeError, match="reordered"):
        guard.require_threshold_signer_startup_readiness(runtime_deps, changed)


@pytest.mark.parametrize("declaration,old,new", (
    (READINESS, "let world = state.world_view();",
     "// No tle_key_session_rosters or parliament_tle_partial_release_signer lookup here.\n"
     "    /* attest_partial_release_capability is governance-local */\n"
     "    let  world  =\n        state.world_view( ) ;"),
    (READINESS, BEACON_CUSTODY_CALL,
     "        require_global_beacon_capability_for_local_seat_v1(local_signer_index, "
     "runtime_deps.sumeragi_global_beacon_partial_signer.as_deref(), session,)?;\n"),
    (READINESS, "\"active global-beacon key session is absent\"",
     "\"active global-beacon key session is absent; Parliament TLE custody is never read\""),
    (BEACON_CAPABILITY, "let attestation = signer",
     "// sign_partial_release( and .sign_partial( stay out of startup.\n"
     "    let attestation = signer"),
    (BEACON_CUSTODY_TEST, "assert!(observer_signer.attestation_calls().is_empty());",
     "assert!( observer_signer.attestation_calls().is_empty() ); /* observer: no seat */"),
))
def test_threshold_signer_readiness_accepts_comment_and_whitespace_changes(
    declaration: str, old: str, new: str,
) -> None:
    """Comments, literal wording and layout neither satisfy nor violate the contract."""
    runtime_deps, daemon = _readiness_sources()
    body = guard.rust_item(runtime_deps, declaration, RUNTIME_DEPS_PATH)
    assert body.count(old) == 1
    changed = runtime_deps.replace(body, body.replace(old, new), 1)
    assert changed != runtime_deps
    guard.require_threshold_signer_startup_readiness(changed, daemon)
    guard.require_threshold_signer_startup_readiness(
        changed, daemon.replace(DAEMON_PREFLIGHT, DAEMON_PREFLIGHT.replace(
            "                .await\n", "                // awaited before consensus\n"
            "                .await\n"), 1),
    )


def test_strip_rust_comments_keeps_literals_and_agrees_with_the_shared_lexer() -> None:
    """Only comments are blanked; quotes, raw strings and lifetimes keep their text."""
    source = (
        'fn a<\'x>(v: &\'x str) { let s = "// not a comment /* nor this */"; /* gone\n'
        ' /* nested */ */ let r = br#"a"//b"#; let c = \'"\'; let e = \'\\\'\'; // tail\n'
        ' let b = b"\\"//"; }'
    )
    stripped = guard.strip_rust_comments(source)
    assert len(stripped) == len(source)
    assert stripped.count("\n") == source.count("\n")
    for kept in ('"// not a comment /* nor this */"', 'br#"a"//b"#', "'\"'", "'\\''",
                 'b"\\"//"', "<'x>", "&'x str"):
        assert kept in stripped
    for dropped in ("gone", "nested", "tail"):
        assert dropped not in stripped


FEE_BOUNDARY_PATHS = (
    "crates/iroha_core/src/validation_fee.rs",
    "crates/iroha_core/src/deferred_authority.rs",
    "crates/iroha_core/src/retail_fee.rs",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs",
    "crates/iroha_core/src/tx.rs",
    "crates/iroha_core/src/lib.rs",
    "crates/iroha_core/src/tx/authority_admission.rs",
)


def _fee_boundary_sources() -> dict[str, str]:
    return {path: guard.read(path) for path in FEE_BOUNDARY_PATHS}


def _check_fee_boundary(sources: dict[str, str]) -> None:
    guard.require_signed_deferred_authority_and_native_fees(
        *(sources[path] for path in FEE_BOUNDARY_PATHS)
    )


def test_signed_staking_fee_boundary_baseline() -> None:
    """Signed staking authority and native payment fees keep their distinct owners."""
    _check_fee_boundary(_fee_boundary_sources())


@pytest.mark.parametrize(
    "path,original,replacement",
    (
        (
            "crates/iroha_core/src/validation_fee.rs",
            "crate::deferred_authority::reject_opaque_instruction_authority(",
            "crate::deferred_authority::unchecked_opaque_operations(",
        ),
        (
            "crates/iroha_core/src/deferred_authority.rs",
            "return iroha_data_model::isi::wire_id_of::<$ty>();",
            "return None;",
        ),
        (
            "crates/iroha_core/src/deferred_authority.rs",
            "monetary_staking_wire_id(instruction)",
            "None::<&'static str>",
        ),
        (
            # The opaque-authority traversal owns this arm; the SCCP outbound
            # scan above it matches the same variant and is not this boundary.
            "crates/iroha_core/src/deferred_authority.rs",
            "Executable::IvmProved(proved) => {\n                reject_opaque_committee_operations_with(",
            "Executable::IvmProved(_)\n                if false => {\n"
            "                reject_opaque_committee_operations_with(",
        ),
        (
            "crates/iroha_core/src/deferred_authority.rs",
            "        BondPublicLaneStake,\n        FinalizePublicLaneUnbond,\n        SlashPublicLaneValidator,",
            "        BondPublicLaneStake,\n        NonMonetaryWithdrawal,\n        SlashPublicLaneValidator,",
        ),
        (
            "crates/iroha_core/src/smartcontracts/isi/asset.rs",
            "retail_payment: matches!(\n"
            "                    source_policy,\n"
            "                    NumericAssetTransferSourcePolicy::User\n"
            "                        | NumericAssetTransferSourcePolicy::PrivacyPoolDeposit(_)\n"
            "                ),",
            "retail_payment: false,",
        ),
        (
            "crates/iroha_core/src/retail_fee.rs",
            "source.definition() != &policy.ds_asset_id", "false",
        ),
    ),
)
def test_signed_staking_fee_boundary_rejects_omitted_guards(
    path: str, original: str, replacement: str
) -> None:
    """Policy absence, nested overlays and actual payment assets cannot mask a leg."""
    sources = _fee_boundary_sources()
    _check_fee_boundary(sources)
    assert original in sources[path]
    sources[path] = sources[path].replace(original, replacement, 1)
    with pytest.raises(RuntimeError, match="missing modeled source binding"):
        _check_fee_boundary(sources)


def test_proved_execution_refusal_is_fixed_and_returned_before_dispatch() -> None:
    """Neither a different error nor a discarded refusal satisfies the binding."""
    overlay = guard.read("crates/iroha_core/src/pipeline/overlay.rs")
    executor = guard.read("crates/iroha_core/src/executor.rs")
    guard.require_proved_execution_refusal(overlay, executor)
    with pytest.raises(RuntimeError, match="changed proved execution refusal"):
        guard.require_proved_execution_refusal(
            overlay.replace("IvmProved requires the complete", "IvmProved  requires the complete"),
            executor,
        )
    with pytest.raises(RuntimeError, match="must return the fixed refusal"):
        guard.require_proved_execution_refusal(
            overlay,
            executor.replace(
                "return Err(overlay_build_error_to_attempt_validation_fail(",
                "let _ = Err(overlay_build_error_to_attempt_validation_fail(",
            ),
        )


def test_proved_trigger_registration_cannot_downgrade_to_plain_ivm() -> None:
    """A proof-carrying trigger must fail before its bytecode is registered."""
    source = guard.read("crates/iroha_core/src/smartcontracts/isi/triggers/set.rs")
    guard.require_proved_trigger_rejection(source)
    missing_rejection = source.replace(
        "Executable::IvmProved(_) => return Err(Error::ProofBackedTriggerUnavailable)",
        "Executable::IvmProved(_) => unreachable!()",
        1,
    )
    with pytest.raises(RuntimeError, match=r"missing modeled source binding\(s\)"):
        guard.require_proved_trigger_rejection(missing_rejection)
    with pytest.raises(RuntimeError, match="downgraded to plain bytecode"):
        guard.require_proved_trigger_rejection(source + "\nlet bytes = proved.bytecode;\n")


@pytest.mark.parametrize("columns", [60, 80, 120])
def test_source_contract_cli_help(columns: int, monkeypatch: pytest.MonkeyPatch) -> None:
    """Check the documented prerequisites independently of terminal wrapping."""
    monkeypatch.setenv("COLUMNS", str(columns))
    result = subprocess.run(
        [sys.executable, guard.__file__, "--help"], capture_output=True, text=True
    )
    assert result.returncode == 0
    description = " ".join(result.stdout.split())
    assert "read-only" in description
    assert "no third-party dependencies" in description
    assert result.stderr == ""


@pytest.mark.parametrize(
    "order",
    (
        "!public_finding.endorsing_assignments.windows(2).all(|pair| pair[0] < pair[1])",
        "!public_finding\n\t.endorsing_assignments\n\t.windows(2)"
        "\n\t.all(|pair| pair[0] < pair[1])",
        "! public_finding . endorsing_assignments . windows ( 2 )"
        " . all ( | pair | pair [ 0 ] < pair [ 1 ] )",
    ),
)
def test_endorsement_order_accepts_rust_whitespace_changes(order: str) -> None:
    """Line wrapping and indentation do not alter strict supporter ordering."""
    source = guard.read(TYPES_PATH)
    guard.require_public_finding_endorsement_order(source)
    assert source.count(ENDORSEMENT_ORDER) == 1
    guard.require_public_finding_endorsement_order(source.replace(ENDORSEMENT_ORDER, order))


@pytest.mark.parametrize(
    "order",
    (
        ENDORSEMENT_ORDER.replace("<", "<="),
        ENDORSEMENT_ORDER.replace("<", ">"),
        ENDORSEMENT_ORDER.replace("windows(2)", "windows(3)"),
        ENDORSEMENT_ORDER.removeprefix("!"),
        ENDORSEMENT_ORDER.replace("pair[0] < pair[1]", "true"),
        "false",
    ),
)
def test_endorsement_order_rejects_weakened_certificate_guard(order: str) -> None:
    """Duplicates, reversed comparisons and removed checks cannot satisfy the contract."""
    source = guard.read(TYPES_PATH)
    guard.require_public_finding_endorsement_order(source)
    assert source.count(ENDORSEMENT_ORDER) == 1
    mutated = source.replace(ENDORSEMENT_ORDER, order)
    # An intact snippet elsewhere cannot stand in for certificate validation.
    mutated += "\n/* " + ENDORSEMENT_ORDER + " */\n"
    with pytest.raises(RuntimeError, match="certificate validation must reject supporters"):
        guard.require_public_finding_endorsement_order(mutated)


@pytest.mark.parametrize(
    "removed,replacement",
    (
        ("entry.request.request_height != current_height", "false"),
        ("ensure_parliament_logical_beacon_v1(", "unchecked_logical_beacon("),
        ("entry.request.target_seats != configured_target", "false"),
        (
            "ParliamentDecisionModeV1::HiddenBindingBallot",
            "ParliamentDecisionModeV1::PublicFinding",
        ),
        (
            "if !crate::governance::parliament::hidden_ballot_population",
            "if crate::governance::parliament::hidden_ballot_population",
        ),
        ("expected_candidates.len()", "0"),
        ("&& hidden_body_requested", "|| hidden_body_requested"),
        (".record_hidden_sortition_capacity_failure_batch(", ".register_sortition_request_batch("),
        (".register_sortition_request_batch(", ".record_hidden_sortition_capacity_failure_batch("),
        (
            "ParliamentNoResultKindV1::SortitionRetriesExhausted",
            "ParliamentNoResultKindV1::RandomnessRedrawBudgetExhausted",
        ),
    ),
)
def test_sortition_registration_rejects_missing_shared_guards(
    removed: str, replacement: str
) -> None:
    """Both registration paths retain the helper's height, authority and capacity checks."""
    source = guard.read_rust_with_includes(WORLD_PATH)
    guard.require_sortition_registration_guards(source)
    helper = guard.section(
        source,
        "    fn apply_parliament_sortition_request_batch_v1(",
        "    fn ensure_parliament_logical_beacon_v1(",
        WORLD_PATH,
    )
    assert helper.count(removed) == 1
    mutated = source.replace(helper, helper.replace(removed, replacement))
    with pytest.raises(RuntimeError, match=WORLD_PATH):
        guard.require_sortition_registration_guards(mutated)


@pytest.mark.parametrize("initial", (False, True))
@pytest.mark.parametrize("bypass", (False, True))
def test_sortition_registration_rejects_disconnected_admission(
    initial: bool, bypass: bool
) -> None:
    """An unused correct helper cannot authenticate a transition or substituted candidates."""
    source = guard.read_rust_with_includes(WORLD_PATH)
    guard.require_sortition_registration_guards(source)
    start, end, candidates = (
        (
            "gov::ParliamentLifecycleTransitionV1::RegisterInitialSortition => {",
            "gov::ParliamentLifecycleTransitionV1::RegisterSortitionRequest(payload) => {",
            "&(candidates),",
        )
        if initial
        else (
            "gov::ParliamentLifecycleTransitionV1::RegisterSortitionRequest(payload) => {",
            "gov::ParliamentLifecycleTransitionV1::ConsumeSortitionPulseBatch(payload) => {",
            "&(expected_candidates),",
        )
    )
    branch = guard.section(source, start, end, WORLD_PATH)
    removed = "apply_parliament_sortition_request_batch_v1(" if bypass else candidates
    replacement = "unchecked_sortition_registration(" if bypass else "&[],"
    assert branch.count(removed) == 1
    mutated = source.replace(branch, branch.replace(removed, replacement))
    with pytest.raises(RuntimeError, match="must use shared sortition admission"):
        guard.require_sortition_registration_guards(mutated)


@pytest.mark.parametrize("initial", (False, True))
def test_sortition_registration_ignores_commented_admission_copies(initial: bool) -> None:
    """A commented copy of the shared admission call cannot authenticate a disconnected transition."""
    source = guard.read_rust_with_includes(WORLD_PATH)
    guard.require_sortition_registration_guards(source)
    start, end, candidates = (
        (
            "gov::ParliamentLifecycleTransitionV1::RegisterInitialSortition => {",
            "gov::ParliamentLifecycleTransitionV1::RegisterSortitionRequest(payload) => {",
            "&(candidates),",
        )
        if initial
        else (
            "gov::ParliamentLifecycleTransitionV1::RegisterSortitionRequest(payload) => {",
            "gov::ParliamentLifecycleTransitionV1::ConsumeSortitionPulseBatch(payload) => {",
            "&(expected_candidates),",
        )
    )
    branch = guard.section(source, start, end, WORLD_PATH)
    live = "apply_parliament_sortition_request_batch_v1("
    assert branch.count(live) == 1 and source.count(start + branch) == 1
    decoy = (
        "\n            // no_result_kind = apply_parliament_sortition_request_batch_v1("
        f"&mut attempt, payload, {candidates} state_transaction)?;"
    )
    mutated = source.replace(
        start + branch,
        start + decoy + branch.replace(live, "unchecked_sortition_registration("),
        1,
    )
    with pytest.raises(RuntimeError, match="must use shared sortition admission"):
        guard.require_sortition_registration_guards(mutated)


@pytest.mark.parametrize("path", (TYPES_PATH, WORLD_PATH))
def test_production_checker_enforces_repaired_guards(
    path: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Run actual negative source mutations through the complete production entrypoint."""
    original_read = guard.read
    source = original_read(path)
    if path == TYPES_PATH:
        assert source.count(ENDORSEMENT_ORDER) == 1
        mutated = source.replace(ENDORSEMENT_ORDER, ENDORSEMENT_ORDER.replace("<", "<="))
        message = "certificate validation must reject supporters"
    else:
        original_call = "no_result_kind = apply_parliament_sortition_request_batch_v1("
        assert original_call in source
        mutated = source.replace(
            original_call, "no_result_kind = unchecked_sortition_registration(", 1
        )
        message = "must use shared sortition admission"
    monkeypatch.setattr(
        guard, "read", lambda relative: mutated if relative == path else original_read(relative)
    )
    with pytest.raises(RuntimeError, match=message):
        guard.main()


STATE_PATH = "crates/iroha_core/src/state.rs"
PUBLICATION_PATH = "crates/iroha_core/src/state/publication.rs"
EXPIRY_CALL = (
    "Self::apply_block_start_private_settlement_expiry(&mut sb, now_h)\n"
    "            .map_err(StateBlockStartError::Storage)?;"
)
# The one positioned pass: SCCP's rank-three work, the baseline Parliament enactments between
# G2c and G3, then the same pass's pause enactments.
ENACTMENT_CALL = (
    "governance_start::run(&mut sb, |sb| {\n"
    "            Self::apply_block_start_parliament_enactments(sb, now_h)\n"
    "        })?;"
)
SCCP_BEGIN_CALL = (
    "crate::smartcontracts::isi::sccp::hook::begin_block(&mut sb)\n"
    "            .map_err(StateBlockStartError::Storage)?;"
)
SCCP_LAPSE_CALL = (
    "crate::smartcontracts::isi::sccp::pause_lifecycle::lapse_after_enactments(&mut sb)\n"
    "            .map_err(StateBlockStartError::Storage)?;"
)
SCCP_DRAW_CALL = "crate::smartcontracts::isi::sccp::fast_pause::draw::at_boundary(&mut sb)?;"
SORAFS_TERM_PASS = (
    "if crate::runtime::sorafs_authority_enabled(sb.world.runtime_selection())\n"
    "            .map_err(|error| StateBlockStartError::Policy(error.to_string()))?\n"
    "            && (sb.world.sorafs_authority_proposals.iter().next().is_some()\n"
    "                || sb.world.sorafs_authority_leases.iter().next().is_some())\n"
    "        {\n            let mut terms = sb.try_transaction()?;\n"
    "            let result = crate::smartcontracts::isi::sorafs_authority::advance_terms(&mut terms);\n"
    "            terms\n                .ensure_execution_ready()\n"
    "                .map_err(StateBlockStartError::ExecutionDeferred)?;\n"
    "            result.map_err(|error| {\n"
    "                StateBlockStartError::Policy(format!(\"authority term execution: {error:?}\"))\n"
    "            })?;\n            terms.apply();\n        }"
)
START_WRAPPER ="fn block_with_owned_start_stages<'state, E: std::fmt::Debug, T, R>("
START_CONSTRUCTOR = "fn block_with_owned_start_stages_with_carrier<'state, E: std::fmt::Debug, T, R>("


def test_block_start_phase_call_order_baseline_and_mandatory_construction(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """The call boundary passes, but construction remains a separate required guard."""
    source = guard.read(STATE_PATH)
    guard.require_block_start_phase_call_order(source)
    body = ast.parse(inspect.getsource(guard.require_block_start_enactment_phases))
    calls = [node.func.id for node in ast.walk(body) if isinstance(node, ast.Call)
             and isinstance(node.func, ast.Name)]
    assert calls.count("require_block_start_phase_call_order") == 1
    assert calls.count("require_block_start_construction") == 1
    observed = []

    def construction_still_required(actual: str) -> None:
        observed.append(actual)
        raise RuntimeError("separate construction guard reached")

    monkeypatch.setattr(guard, "require_block_start_construction", construction_still_required)
    with pytest.raises(RuntimeError, match="separate construction guard reached"):
        guard.require_block_start_enactment_phases(source)
    assert observed == [source]
    observed.clear()
    with pytest.raises(RuntimeError, match="start phases"):
        guard.require_block_start_enactment_phases(source.replace(ENACTMENT_CALL, "", 1))
    assert observed == []


@pytest.mark.parametrize("call", (SCCP_DRAW_CALL, ENACTMENT_CALL))
@pytest.mark.parametrize("mutation", ("missing", "duplicate", "foreign", "conditional", "swallowed", "late"))
def test_block_start_phase_call_order_sccp_owners(call: str, mutation: str) -> None:
    """Every new call keeps its original block, one use, order and typed failure."""
    source = guard.read(STATE_PATH)
    assert source.count(call) == 1
    if mutation == "missing":
        replacement = ""
    elif mutation == "duplicate":
        replacement = call + call
    elif mutation == "foreign":
        replacement = call.replace("&mut sb", "&mut other")
    elif mutation == "conditional":
        replacement = "if false { " + call + " }"
    elif mutation == "swallowed":
        replacement = call.replace("?;", ".unwrap();")
    else:
        replacement = ""
    changed = source.replace(call, replacement, 1)
    if mutation == "late":
        anchor = "sb.start_of_block_effects_applied = true;"
        assert changed.count(anchor) == 1
        changed = changed.replace(anchor, anchor + call, 1)
    changed += "\n/* intact disconnected call: " + call + " */\n"
    with pytest.raises(RuntimeError, match="start phases"):
        guard.require_block_start_phase_call_order(changed)


@pytest.mark.parametrize("first,second", (
    (SCCP_BEGIN_CALL, SCCP_DRAW_CALL), (SCCP_DRAW_CALL, ENACTMENT_CALL),
    (ENACTMENT_CALL, SCCP_LAPSE_CALL), (SORAFS_TERM_PASS, EXPIRY_CALL),
    (SORAFS_TERM_PASS, ENACTMENT_CALL),
))
def test_block_start_phase_call_order_sccp_order(first: str, second: str) -> None:
    source = guard.read(STATE_PATH)
    assert source.count(first) == source.count(second) == 1
    changed = source.replace(first, "SWAP_PHASE", 1).replace(second, first, 1).replace("SWAP_PHASE", second, 1)
    with pytest.raises(RuntimeError, match="start phases"):
        guard.require_block_start_phase_call_order(changed)


@pytest.mark.parametrize("original,replacement", (
    (ENACTMENT_CALL, ENACTMENT_CALL.replace("&mut sb, |sb|", "&mut other, |sb|")),
    (ENACTMENT_CALL, ENACTMENT_CALL.replace("(sb, now_h)", "(other, now_h)")),
    (ENACTMENT_CALL, ENACTMENT_CALL.replace("governance_start::run", "governance_start::run_on_global_chain")),
    # The baseline enactments alone are not the pass.
    (ENACTMENT_CALL, "Self::apply_block_start_parliament_enactments(&mut sb, now_h)?;"),
    ("let now_h = sb._curr_block.height().get();", "let now_h = other._curr_block.height().get();"),
    # The SoraFS term pass keeps its own complete rollback boundary on the same block.
    ("let mut terms = sb.try_transaction()?;", "let mut terms = other.try_transaction()?;"),
    ("            terms.apply();\n", "            drop(terms);\n"),
    (".map_err(StateBlockStartError::ExecutionDeferred)?;\n            result.map_err(",
     ".ok();\n            result.map_err("),
))
def test_block_start_phase_call_order_batch_and_height(original: str, replacement: str) -> None:
    source = guard.read(STATE_PATH)
    constructor = guard.rust_item(source, START_CONSTRUCTOR, STATE_PATH)
    assert constructor.count(original) == 1
    changed = source.replace(constructor, constructor.replace(original, replacement, 1), 1)
    with pytest.raises(RuntimeError, match="start phases"):
        guard.require_block_start_phase_call_order(changed)


@pytest.mark.parametrize("declaration", (START_WRAPPER, START_CONSTRUCTOR))
@pytest.mark.parametrize("mutation", ("comment_gap_disabled", "raw_inner_disabled", "foreign", "trait", "module", "macro"))
def test_block_start_phase_call_order_refuses_disconnected_owner(declaration: str, mutation: str) -> None:
    source = guard.read(STATE_PATH)
    item = guard.rust_item(source, declaration, STATE_PATH)
    if mutation in ("comment_gap_disabled", "raw_inner_disabled"):
        changed = item[:item.index("{")] + "{ Err(other_error()) }"
        name = declaration.split("fn ", 1)[1].split("<", 1)[0]
        changed = changed.replace("fn " + name, "fn " + ("r#" if mutation == "raw_inner_disabled" else "") + name + " /* gap */ ", 1)
        source = source.replace(item, changed, 1)
        wrapper = ("impl State { #![cfg(any())] const GAP: () = (); " if mutation == "raw_inner_disabled"
                   else "#[cfg(any())] impl State { ")
    else:
        source = source.replace(item, "", 1)
        wrapper = {"foreign": "impl ForeignState { ", "trait": "impl Other for State { ",
                   "module": "mod disconnected { impl State { ", "macro": "unused! { impl State { "}[mutation]
    source += "\n" + wrapper + item + (" } }" if mutation in ("module", "macro") else " }")
    with pytest.raises(RuntimeError, match="(unconditional|one live declaration)"):
        guard.require_block_start_phase_call_order(source)


@pytest.mark.parametrize("mutation", ("early_success", "outer_condition", "closure", "recovered_error", "literal", "signature"))
def test_block_start_phase_call_order_complete_body_refuses_bypass(mutation: str) -> None:
    """Intact phase text cannot survive inside a disconnected or bypassed body."""
    source = guard.read(STATE_PATH)
    item = guard.rust_item(source, START_CONSTRUCTOR, STATE_PATH)
    if mutation == "early_success":
        anchor = "        // Height-trigger: open/close referenda at scheduled heights"
        changed = item.replace(anchor, "        return Ok((sb, other_result()));\n" + anchor, 1)
    elif mutation in ("outer_condition", "closure"):
        anchor = "        // Height-trigger: open/close referenda at scheduled heights"
        opening = "        if source_condition() {\n" if mutation == "outer_condition" else "        let disconnected = || {\n"
        changed = item.replace(anchor, opening + anchor, 1)
        closing = "\n        } else { Err(other_error()) }\n" if mutation == "outer_condition" else "\n        }; Err(other_error())\n"
        changed = changed[:-1] + closing + "}"
    elif mutation == "recovered_error":
        anchor = "        // Height-trigger: open/close referenda at scheduled heights"
        changed = item.replace(anchor, "        return Err(other_error()).or_else(|_| Ok((sb, other_result())));\n" + anchor, 1)
    elif mutation == "literal":
        changed = item.replace('"telemetry"', '"tele metry"', 1)
    else:
        changed = item.replace("after_start: impl FnOnce", "after_start: impl FnMut", 1)
    assert changed != item
    source = source.replace(item, changed, 1)
    with pytest.raises(RuntimeError, match="start phases changed their reviewed complete entry bodies"):
        guard.require_block_start_phase_call_order(source)


GOVERNANCE_START_PATH = "crates/iroha_core/src/state/governance_start.rs"


def test_governance_start_dispatch_is_pinned_to_the_selected_global_root() -> None:
    """The positioned pass runs once on the global chain, Parliament only where installed."""
    guard.require_governance_start_dispatch(guard.read(GOVERNANCE_START_PATH))


@pytest.mark.parametrize("original,replacement", (
    # The pass would run on a lane or private root.
    ("if state.sumeragi_schedule.original_root_scope() != Some(SumeragiRootScope::Global) {\n"
     "        return before_enactments(state);\n    }\n",
     ""),
    # The selection gate would be bypassed.
    ("let installed = crate::runtime::parliament_anonymous_installed(state.world.runtime_selection())",
     "let installed = true || crate::runtime::parliament_anonymous_installed(state.world.runtime_selection())"),
    # A block of a root without the family would reserve a partition.
    ("if installed {\n        state.governance_start_outputs = Some(report.rows);\n    }",
     "state.governance_start_outputs = Some(report.rows);"),
    # The pass's applied flag would not reach K2.
    ("state.governance_due_applied = report.governance_due_applied();", ""),
    # A local refusal would become a verdict on the block.
    ("let local = error.is_local()", "let local = false && error.is_local()"),
    ("AnonymousPassWorldErrorV1::Storage(error) if local => StateBlockStartError::Storage(error),",
     "AnonymousPassWorldErrorV1::Storage(error) if local => StateBlockStartError::Policy(String::new()),"),
))
def test_governance_start_dispatch_refuses_a_changed_gate(original: str, replacement: str) -> None:
    source = guard.read(GOVERNANCE_START_PATH)
    assert source.count(original) == 1, original
    with pytest.raises(RuntimeError, match="governance_start.rs"):
        guard.require_governance_start_dispatch(source.replace(original, replacement, 1))


def test_block_start_phase_call_order_allows_code_comments_and_spacing() -> None:
    source = guard.read(STATE_PATH)
    source = source.replace(
        "governance_start::run(&mut sb, |sb| {",
        "governance_start :: run( &mut sb , /* one pass */ |sb| {", 1)
    source = source.replace("let now_h = sb._curr_block.height().get();", "let now_h = /* same height */ sb._curr_block.height().get();", 1)
    guard.require_block_start_phase_call_order(source)


def test_block_start_phase_helpers_preserve_original_order_and_custody() -> None:
    """The extracted production phases use the same original block before execution."""
    guard.require_block_start_enactment_phases(guard.read(STATE_PATH))
    body = ast.parse(inspect.getsource(guard.main))
    calls = [node.func.id for node in ast.walk(body)
             if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)]
    assert calls.count("require_block_start_enactment_phases") == 1


@pytest.mark.parametrize("original,replacement", (
    ("            world_cut_capture: None,", "            world_cut_capture: Some(foreign_capture),"),
    ("                    drop(self.world_cut_capture.take());", "                    // lost original World-cut capture retirement"),
    ("                    mv::BlockRetirement::release_writers(self);", "                    drop(self.world_cut_capture.take()); mv::BlockRetirement::release_writers(self);"),
), ids=("foreign-world-cut-capture", "lost-world-cut-capture-retirement", "world-cut-refund-before-writer-release"))
def test_shared_start_construction_retains_world_cut_capture_retirement(original: str, replacement: str) -> None:
    """The new journal capture remains empty at construction and retires after original writers."""
    source = guard.read(STATE_PATH)
    guard.require_block_start_construction(source)
    assert source.count(original) == 1
    changed = source.replace(original, replacement, 1) + "\n/* " + original + " */\n"
    assert changed != source
    with pytest.raises(RuntimeError, match="original armed State owner"):
        guard.require_block_start_construction(changed)


CONSTRUCTION_PATH = "crates/iroha_core/src/state/state_block_construction.rs"


@pytest.mark.parametrize("target,original,replacement", (
    ("state", "construct_acquired_block(acquired, curr_block, Box::new)",
     "construct_acquired_block(other, curr_block, Box::new)"),
    ("state", "construct_acquired_block(acquired, curr_block, Box::new)",
     "construct_acquired_block(acquired, other_header, Box::new)"),
    ("state", "construct_acquired_block(acquired, curr_block, Box::new)",
     "construct_acquired_block(acquired, curr_block, discard_original)"),
    ("state", '#[path = "state/state_block_construction.rs"]',
     '#[path = "state/other_construction.rs"]'),
    ("helper", "let mut original = Some(acquired);", "let mut original = Some(other);"),
    ("helper", "finish_state_block_construction(|| {", "finish_state_block_construction(move || {"),
    ("fields", "                world,", "                world: World::default().block(),"),
    ("fields", "transactions: storage_transactions::TransactionsBlockField::new(transactions),",
     "transactions: storage_transactions::TransactionsBlockField::new(other_transactions),"),
    ("fields", "_da_rewind_releases: da_rewind_releases,",
     "_da_rewind_releases: foreign_releases,"),
    ("fields", "native_execution_tip: block_field::BlockField::new(native_execution_tip),",
     "native_execution_tip: block_field::BlockField::new(other_tip),"),
    ("fields", "_curr_block: curr_block,", "_curr_block: other_header,"),
    ("fields", "start_of_block_effects_applied: false,", "start_of_block_effects_applied: true,"),
    ("fields", "pending_parliament_telemetry_events\n                    .take()",
     "other_parliament_events\n                    .take()"),
    ("helper", "let block = StateBlock::from_fields(StateBlockFields {",
     "let block = StateBlockFields {"),
    ("helper", 'finish.take().expect("original State finish continuation")(block)',
     'finish.take().expect("original State finish continuation")(other_block)'),
    ("helper", "    finish()\n}", "    unreachable!()\n}"),
    ("state", "            fields: Some(fields),", "            fields: None,"),
    ("state", "        mv::BlockRetirement::release_writers(self);", "        // discarded original writers"),
), ids=(
    "foreign-acquisition", "foreign-header", "substitute-continuation", "foreign-helper-module",
    "substitute-held-owner", "move-owned-finish", "substitute-world", "substitute-membership",
    "substitute-da-rewind-releases", "substitute-native-tip", "substitute-carrier-header", "premature-start-flag", "substitute-parliament-buffer",
    "unarmed-final-handoff", "discard-final-original", "disconnected-outlined-finish",
    "empty-executing-owner", "lost-executing-retirement",
))
def test_shared_start_construction_retains_exact_original_owner(
    target: str, original: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """The defining helper, original fields and armed continuation must all join."""
    source = guard.read(STATE_PATH)
    helper = guard.read(CONSTRUCTION_PATH)
    guard.require_block_start_enactment_phases(source)
    text = source if target == "state" else helper
    if target == "fields":
        fields = guard.section(text, "let block = StateBlock::from_fields(StateBlockFields {",
                               'finish.take().expect("original State finish continuation")(block)',
                               CONSTRUCTION_PATH)
        assert fields.count(original) == 1
        mutated = text.replace(fields, fields.replace(original, replacement, 1), 1)
    else:
        assert text.count(original) == 1
        mutated = text.replace(original, replacement, 1)
    # A disconnected intact spelling in a comment is not an original owner.
    mutated += "\n/* " + original + " */\n"
    if target == "state":
        source = mutated
    else:
        original_read = guard.read
        monkeypatch.setattr(guard, "read", lambda path:
                            mutated if path == CONSTRUCTION_PATH else original_read(path))
    with pytest.raises(RuntimeError, match="start (construction|phases)"):
        guard.require_block_start_enactment_phases(source)


CONSTRUCTION_CFG = '#[cfg(any(test, feature = "iroha-core-tests", feature = "bench"))]'
CONSTRUCTION_ACQUISITION_PATH = "crates/iroha_core/src/state/canonical_runtime/acquisition.rs"
CONSTRUCTION_HYDRATION_PATH = "crates/iroha_core/src/state/da_hydration.rs"
CONSTRUCTION_RUNTIME_PATH = "crates/iroha_core/src/state/canonical_runtime.rs"
CONSTRUCTION_POLICY_PATH = "crates/iroha_core/src/state/canonical_runtime/static_policy.rs"


@pytest.mark.parametrize("path,original,replacement", (
    (CONSTRUCTION_PATH, "            self,\n            &acquired.world,\n        ));",
     "            foreign_state,\n            &acquired.world,\n        ));"),
    (CONSTRUCTION_PATH, "            self,\n            &acquired.world,\n        ));",
     "            self,\n            &foreign.world,\n        ));"),
    (CONSTRUCTION_PATH, "network_signatures: Vec::new(),", "network_signatures: foreign_signatures,"),
    (CONSTRUCTION_PATH, "pending_public_lane_slash_observability = Some(SlashObservations::default());",
     "pending_public_lane_slash_observability = Some(other_observations);"),
    (CONSTRUCTION_PATH, "genesis_runtime_foundation: None,", "genesis_runtime_foundation: Some(foreign_foundation),"),
    (CONSTRUCTION_PATH, "ivm_elections_cache: ivm_elections::SnapshotCache::new(),",
     "ivm_elections_cache: foreign_cache,"),
    (CONSTRUCTION_PATH, "ivm_zk_roots_cache: ivm_zk_roots::SnapshotCache::new(),",
     "ivm_zk_roots_cache: foreign_cache,"),
    (CONSTRUCTION_RUNTIME_PATH, "pending.finish(&mut projection, privacy)",
     "pending.finish(&mut projection, foreign_privacy)"),
    (CONSTRUCTION_RUNTIME_PATH, "static_inputs: StaticExecutionPolicy::capture(state, world),",
     "static_inputs: StaticExecutionPolicy::capture(foreign_state, world),"),
    (CONSTRUCTION_RUNTIME_PATH, "static_inputs: StaticExecutionPolicy::capture(state, world),",
     "static_inputs: StaticExecutionPolicy::capture(state, foreign_world),"),
    (CONSTRUCTION_POLICY_PATH, "oracle: state.oracle.clone(),", "oracle: foreign.oracle.clone(),"),
    (CONSTRUCTION_POLICY_PATH, "crypto: state.crypto(),", "crypto: foreign.crypto(),"),
    (CONSTRUCTION_POLICY_PATH, "gov: state.gov.clone(),", "gov: foreign.gov.clone(),"),
    (CONSTRUCTION_POLICY_PATH, "                &state.content,", "                &foreign.content,"),
    (CONSTRUCTION_POLICY_PATH, "                &state.settlement,", "                &foreign.settlement,"),
    (CONSTRUCTION_POLICY_PATH, "                selection, parameters,", "                foreign_selection, parameters,"),
    (CONSTRUCTION_POLICY_PATH, "let selection = world.runtime_selection();",
     "let selection = foreign.runtime_selection();"),
    (CONSTRUCTION_POLICY_PATH, "let parameters = world.parameters();", "let parameters = foreign.parameters();"),
    (CONSTRUCTION_POLICY_PATH, "\n    _original: (),", "\n    pub _original: (),"),
    (CONSTRUCTION_POLICY_PATH, "pub(super) fn capture(", "pub fn capture("),
))
def test_construction_keeps_original_static_policy_and_unverified_initial_state(
    path: str, original: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Shared policy capture cannot change source or manufacture signature/cache authority."""
    state = guard.read(STATE_PATH)
    guard.require_block_start_construction(state)
    source = guard.read(path)
    assert source.count(original) == 1
    changed = source.replace(original, replacement, 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read",
                        lambda target: changed if target == path else original_read(target))
    with pytest.raises(RuntimeError, match="start construction"):
        guard.require_block_start_construction(state)


@pytest.mark.parametrize("replacement", (False, True), ids=("ordinary", "replacement"))
@pytest.mark.parametrize("mutation", ("pool", "retry", "refusal", "world", "late_fill"))
def test_block_start_carrier_admission_preserves_the_original_cut(replacement: bool, mutation: str) -> None:
    """Both owners reserve from the history pool and fill before effects on the acquired cut."""
    source = guard.read(STATE_PATH)
    if replacement:
        declaration = "fn block_and_revert_with_pristine_carrier_stage_inner<E: std::fmt::Debug>("
        check = guard.require_block_start_construction
        failure = "start construction changed conditional replacement acquisition and handoff"
        world = "&acquired.fields().world"
        boundary = "let mut state_block ="
    else:
        declaration = START_CONSTRUCTOR
        check = guard.require_block_start_phase_call_order
        failure = "start phases changed their reviewed complete entry bodies"
        world = "&sb.world"
        boundary = "let pinned_sortition_anchors ="
    item = guard.rust_item(source, declaration, STATE_PATH)
    if mutation == "late_fill":
        fill = guard.rust_item(item, "if let (Some(source), Some(prepaid)) =", STATE_PATH)
        assert item.count(boundary) == 1
        # Move the original check past the rewind or pristine callback.
        changed = item.replace(fill, "", 1).replace(boundary, fill + "\n" + boundary, 1)
    else:
        original, substitute = {
            "pool": ("&self.kura.transaction_history_budget()", "&self.ivm_execution_budget()"),
            "retry": ("storage_transactions::is_pool_full,", "|_| true,"),
            "refusal": (".map_err(StateBlockStartError::Membership)?", ".ok().flatten()"),
            "world": (f".fill_from_preblock({world}, source)", ".fill_from_preblock(&other.world, source)"),
        }[mutation]
        assert item.count(original) == 1
        changed = item.replace(original, substitute, 1)
    assert changed != item
    with pytest.raises(RuntimeError, match=failure):
        check(source.replace(item, changed, 1))


@pytest.mark.parametrize("mutation", ("foreign_policy", "foreign_reason", "misclassified", "callback_first"))
def test_replacement_construction_refuses_intrinsic_policy_before_callback(mutation: str) -> None:
    """The replacement path has the same refusal ownership as ordinary construction."""
    source = guard.read(STATE_PATH)
    guard.require_block_start_construction(source)
    declaration = "fn block_and_revert_with_pristine_carrier_stage_inner<E: std::fmt::Debug>("
    item = guard.rust_item(source, declaration, STATE_PATH)
    branch = guard.rust_item(item, "if let Some(Err(error)) = &state_block.fastpq_source_quota", STATE_PATH)
    if mutation == "foreign_policy":
        changed = item.replace("&state_block.fastpq_source_quota", "&foreign.fastpq_source_quota", 1)
    elif mutation == "foreign_reason":
        changed = item.replace("StateBlockStartError::Policy(error.clone())", "StateBlockStartError::Policy(foreign_error)", 1)
    elif mutation == "misclassified":
        changed = item.replace("StateBlockStartError::Policy(error.clone())", "StateBlockStartError::ExecutionDeferred(error.clone())", 1)
    else:
        callback = "stage(&mut state_block).map_err(StateBlockStartError::Stage)?;"
        assert item.count(callback) == 1
        changed = item.replace(callback, "", 1).replace(branch, callback + branch, 1)
    assert changed != item
    with pytest.raises(RuntimeError, match="start construction"):
        guard.require_block_start_construction(source.replace(item, changed, 1))


def test_construction_rust_item_exact_attributes_and_semicolon_routes() -> None:
    """Only the chosen exact attribute run is removed for the owner check."""
    source = 'impl Owner { #[cfg(any(test, feature = "bench"))] fn carry() { input() } }'
    attributes = ('#[cfg(any(test, feature = "bench"))]',)
    assert guard.construction_rust_item(source, "fn carry(", "toy", "impl Owner", attributes) == "fn carry() { input() }"
    source = '#[path = "kernel.rs"] mod kernel;'
    assert guard.construction_rust_item(source, "mod kernel;", "toy", attributes=('#[path = "kernel.rs"]',)) == 'mod kernel;'
    source = '#[path/* literal remains exact */ = "kernel.rs"] mod /* route */ kernel ;'
    assert guard.construction_rust_item(source, "mod kernel;", "toy", attributes=('#[path = "kernel.rs"]',)).endswith('kernel ;')


@pytest.mark.parametrize("source", (
    'impl Owner { #[cfg(any())] fn carry() {} }',
    '#[cfg(any())] impl Owner { fn carry() {} }',
    'impl Owner { #![cfg(any())] const GAP: () = (); fn carry() {} }',
    'mod hidden { impl Owner { fn carry() {} } }',
    'wrapper! { impl Owner { fn carry() {} } }',
    'impl Other { fn carry() {} }',
    'impl Trait for Owner { fn carry() {} }',
    'impl Owner { #[cfg(any())] pub fn carry() {} }',
    'impl Owner { async fn carry() {} }',
    'impl Owner { fn carry /* gap */ () {} fn carry\n() {} }',
    'impl Owner { fn r#carry() {} } #[cfg(any())] impl Owner { fn carry() {} }',
    'impl Owner { fn carry() {',
))
def test_construction_rust_item_refuses_disconnected_or_ambiguous_owner(source: str) -> None:
    """Comments, raw names, qualifier prefixes and parent scopes cannot hide an owner."""
    with pytest.raises(RuntimeError):
        guard.construction_rust_item(source, "fn carry(", "toy", "impl Owner")


@pytest.mark.parametrize("source", (
    '#[cfg(any())] #[path = "kernel.rs"] mod kernel;',
    '#[path = "elsewhere.rs"] mod kernel;',
    '#![cfg(any())] const GAP: () = (); #[path = "kernel.rs"] mod kernel;',
    'mod hidden { #[path = "kernel.rs"] mod kernel; }',
    '#[path = "kernel.rs"] mod r#kernel; #[path = "kernel.rs"] mod kernel;',
))
def test_construction_rust_item_refuses_disabled_or_foreign_module_route(source: str) -> None:
    """A semicolon declaration retains its exact path and unconditional parent."""
    with pytest.raises(RuntimeError):
        guard.construction_rust_item(source, "mod kernel;", "toy", attributes=('#[path = "kernel.rs"]',))


@pytest.mark.parametrize("path,anchor", (
    (CONSTRUCTION_ACQUISITION_PATH, '            pub(in crate::state) da_rewind_releases:'),
    (CONSTRUCTION_ACQUISITION_PATH, '                            da_rewind_releases: None,'),
    (CONSTRUCTION_ACQUISITION_PATH, '    pub(in crate::state) fn rewind_da_indexes_to_height('),
    (CONSTRUCTION_HYDRATION_PATH, "pub(super) struct DaRewindReleases<'state>"),
    (CONSTRUCTION_HYDRATION_PATH, "impl<'state> DaRewindReleases<'state>"),
    (CONSTRUCTION_HYDRATION_PATH, '    pub(super) fn rewind_da_indexes_to_height_with_releases('),
    (CONSTRUCTION_PATH, '                da_rewind_releases,'),
    (CONSTRUCTION_PATH, '                _da_rewind_releases: da_rewind_releases,'),
    (CONSTRUCTION_PATH, '                state_write_lock: &self.state_write_lock,'),
    (STATE_PATH, '    _da_rewind_releases: Option<da_hydration::DaRewindReleases'),
    (STATE_PATH, "    state_write_lock: &'state PublicationMutex,"),
    (STATE_PATH, '    fn block_and_revert_with_pristine_carrier_stage_inner<'),
))
@pytest.mark.parametrize("replacement", ('', '#[cfg(any())]', '#[cfg(test)]'))
def test_construction_guard_requires_each_exact_paired_cfg(
    path: str, anchor: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Each DA declaration/init/transfer/kernel and replacement entry has the same gate."""
    source = guard.read(path)
    original = CONSTRUCTION_CFG + '\n' + anchor
    assert source.count(original) == 1
    changed = source.replace(original, replacement + '\n' + anchor, 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda target: changed if target == path else original_read(target))
    with pytest.raises(RuntimeError, match='construction|owner'):
        guard.require_block_start_construction(changed if path == STATE_PATH else original_read(STATE_PATH))


@pytest.mark.parametrize("path,original,replacement", (
    (CONSTRUCTION_ACQUISITION_PATH, 'da_rewind_releases: None,', 'da_rewind_releases: Some(foreign_releases),'),
    (CONSTRUCTION_ACQUISITION_PATH, 'fields.release();', 'drop(fields);'),
    (CONSTRUCTION_ACQUISITION_PATH, 'self.world.release_writers();\n                self.transactions.release_writers();',
     'self.transactions.release_writers();\n                self.world.release_writers();'),
    (CONSTRUCTION_ACQUISITION_PATH, 'self.fields.take().expect("original acquired State fields")',
     'replacement.fields.take().expect("original acquired State fields")'),
    (CONSTRUCTION_ACQUISITION_PATH, 'original.complete = false;', 'original.complete = true;'),
    (CONSTRUCTION_ACQUISITION_PATH, 'std::ptr::eq(self.target, state)', 'true'),
    (CONSTRUCTION_ACQUISITION_PATH, 'get_or_insert_with(|| da_hydration::DaRewindReleases::new(self.target))',
     'get_or_insert_with(|| da_hydration::DaRewindReleases::new(foreign))'),
    (CONSTRUCTION_HYDRATION_PATH, '.try_read()\n            .is_some_and(|ready|',
     '.read()\n            .is_some_and(|ready|'),
    (CONSTRUCTION_HYDRATION_PATH, 'authenticate_native_da_body(block.as_ref(), height_u64, *expected_hash)?;', ''),
    (CONSTRUCTION_HYDRATION_PATH, 'self.kura.taira_heights_without_da()', 'Some(u64::MAX)'),
    (CONSTRUCTION_HYDRATION_PATH, 'if actual != *expected {', 'if false {'),
    (CONSTRUCTION_HYDRATION_PATH, 'self.archived_taira_heights_without_da(&committed_hash_prefix)?',
     'committed_hash_prefix.len()'),
    (CONSTRUCTION_HYDRATION_PATH, 'if header.da_commitments_hash()',
     'if foreign.header().da_commitments_hash()'),
    (CONSTRUCTION_HYDRATION_PATH, '|| header.da_pin_intents_hash()',
     '&& header.da_pin_intents_hash()'),
    (CONSTRUCTION_HYDRATION_PATH, 'bundle.intents().to_vec()',
     'bundle.intents().iter().rev().cloned().collect()'),
    (CONSTRUCTION_HYDRATION_PATH, 'matches!(ready.as_ref(), Some(Ok(())))',
     'ready.as_ref().is_some()'),
    (CONSTRUCTION_HYDRATION_PATH, 'indexes: LaneLifecycleReleases::new(state),', 'indexes: LaneLifecycleReleases::new(foreign),'),
    (CONSTRUCTION_HYDRATION_PATH, 'write_fence: state.state_write_lock.defer_notifications(),', 'write_fence: foreign.state_write_lock.defer_notifications(),'),
    (CONSTRUCTION_HYDRATION_PATH, 'refunds: state.ivm_execution_budget().deferred_refund_batch(),', 'refunds: foreign.ivm_execution_budget().deferred_refund_batch(),'),
    (CONSTRUCTION_HYDRATION_PATH, '        } = releases;\n        let _hydration_guard', '        } = foreign;\n        let _hydration_guard'),
    (CONSTRUCTION_PATH, '        let mut finish = Some(finish);', '        return finish(foreign_block);\n        let mut finish = Some(finish);'),
    (CONSTRUCTION_PATH, 'finish_state_block_construction(|| {', 'finish_state_block_construction(|| { drop(original.take());'),
    (CONSTRUCTION_PATH, '.expect("original State finish continuation")', '.expect("original  State finish continuation")'),
    (CONSTRUCTION_PATH, 'prepared_transfer_digests: Default::default(),',
     'prepared_transfer_digests: foreign_digests,'),
    (STATE_PATH, 'prepared_transfer_digests: crate::fastpq::PreparedTransferDigests,',
     "prepared_transfer_digests: &'state crate::fastpq::PreparedTransferDigests,"),
    (STATE_PATH, '            fields.block_hashes.release_writers();', '            drop(fields.block_hashes);'),
))
def test_construction_guard_refuses_custody_substitution_or_early_release(
    path: str, original: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """The full owned item keeps early returns and hidden aliases outside the approved source."""
    source = guard.read(path)
    assert source.count(original) == 1
    changed = source.replace(original, replacement, 1) + '\n/* intact owner spelling: ' + original + ' */\n'
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda target: changed if target == path else original_read(target))
    with pytest.raises(RuntimeError, match='construction|owner'):
        guard.require_block_start_construction(changed if path == STATE_PATH else original_read(STATE_PATH))


@pytest.mark.parametrize("path,declaration", (
    (STATE_PATH, 'mod state_block_construction;'),
    (STATE_PATH, 'mod canonical_runtime;'),
    (STATE_PATH, 'mod da_hydration;'),
    (CONSTRUCTION_RUNTIME_PATH, 'mod acquisition;'),
    (CONSTRUCTION_RUNTIME_PATH, 'pub(super) use acquisition::{AcquiredRuntimeBlock, AcquiredRuntimeBlockFields};'),
    (CONSTRUCTION_RUNTIME_PATH, 'mod static_policy;'),
    (CONSTRUCTION_RUNTIME_PATH, 'pub use static_policy::StaticExecutionPolicy;'),
))
def test_construction_guard_requires_live_defining_module_routes(
    path: str, declaration: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Intact source files cannot qualify an excluded module or reexport."""
    source = guard.read(path)
    assert source.count(declaration) == 1
    changed = source.replace(declaration, '#[cfg(any())]\n' + declaration, 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda target: changed if target == path else original_read(target))
    with pytest.raises(RuntimeError, match='construction|owner'):
        guard.require_block_start_construction(changed if path == STATE_PATH else original_read(STATE_PATH))


@pytest.mark.parametrize("mutation", ("disabled-impl", "disabled-method", "raw-live-decoy", "inner-attribute", "foreign-impl", "outer-return"))
def test_construction_guard_refuses_actual_constructor_owner_decoys(
    mutation: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """An intact handoff is insufficient if its actual entry owner changed."""
    source = guard.read(CONSTRUCTION_PATH)
    if mutation == "disabled-impl":
        changed = source.replace('impl State {', '#[cfg(any())]\nimpl State {', 1)
    elif mutation == "disabled-method":
        changed = source.replace('    pub(super) fn construct_acquired_block', '    #[cfg(any())]\n    pub(super) fn construct_acquired_block', 1)
    elif mutation == "raw-live-decoy":
        changed = source + '\nimpl State { pub(super) fn r#construct_acquired_block() {} }\n'
    elif mutation == "inner-attribute":
        changed = source.replace('impl State {', 'impl State { #![cfg(any())] const GAP: () = ();', 1)
    elif mutation == "foreign-impl":
        changed = source.replace('impl State {', 'impl Foreign {', 1)
    else:
        changed = source.replace('        let mut finish = Some(finish);', '        return Err(()).or_else(|_| Ok(foreign_block));\n        let mut finish = Some(finish);', 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda target: changed if target == CONSTRUCTION_PATH else original_read(target))
    with pytest.raises(RuntimeError, match='construction|owner'):
        guard.require_block_start_construction(original_read(STATE_PATH))


def test_construction_guard_preserves_comments_code_spacing_and_exact_literals(monkeypatch: pytest.MonkeyPatch) -> None:
    """Changing code whitespace/comments preserves every literal and cfg token."""
    original_read = guard.read
    paths = (CONSTRUCTION_PATH, CONSTRUCTION_ACQUISITION_PATH, CONSTRUCTION_HYDRATION_PATH)
    changed = {path: original_read(path).replace(CONSTRUCTION_CFG, CONSTRUCTION_CFG.replace('cfg(', 'cfg /* scope */ (')) for path in paths}
    changed[CONSTRUCTION_PATH] = changed[CONSTRUCTION_PATH].replace('fn construct_acquired_block', 'fn /* owner */ construct_acquired_block').replace('Some(acquired)', 'Some( /* original */ acquired )')
    monkeypatch.setattr(guard, 'read', lambda target: changed.get(target, original_read(target)))
    guard.require_block_start_construction(original_read(STATE_PATH))


@pytest.mark.parametrize("second_name", ("runtime_cells", "r#runtime_cells"))
def test_construction_rust_item_refuses_textual_macro_shadowing(second_name: str) -> None:
    """Normal and raw macro names share the same textual lookup binding."""
    source = ('macro_rules! runtime_cells { () => { first() } }\n'
              'macro_rules! ' + second_name + ' { () => { second() } }\n'
              'runtime_cells! {}')
    with pytest.raises(RuntimeError, match='construction'):
        guard.construction_rust_item(source, 'macro_rules! runtime_cells', 'toy')


def test_construction_guard_refuses_actual_raw_macro_shadow_with_reordered_retirement(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A compatible later macro copy must not override the checked original release order."""
    source = guard.read(CONSTRUCTION_ACQUISITION_PATH)
    macro = guard.construction_rust_item(source, 'macro_rules! runtime_cells', CONSTRUCTION_ACQUISITION_PATH)
    swapped = macro.replace('macro_rules! runtime_cells', 'macro_rules! r#runtime_cells', 1)
    original = 'self.world.release_writers();\n                self.transactions.release_writers();'
    replacement = 'self.transactions.release_writers();\n                self.world.release_writers();'
    assert swapped.count(original) == 1
    swapped = swapped.replace(original, replacement, 1)
    assert source.count('runtime_cells! {') == 1
    changed = source.replace('runtime_cells! {', swapped + '\n\nruntime_cells! {', 1)
    original_read = guard.read
    monkeypatch.setattr(guard, 'read', lambda target: changed if target == CONSTRUCTION_ACQUISITION_PATH else original_read(target))
    with pytest.raises(RuntimeError, match='equivalent macro names'):
        guard.require_block_start_construction(original_read(STATE_PATH))


@pytest.mark.parametrize("path", (
    CONSTRUCTION_PATH, CONSTRUCTION_RUNTIME_PATH,
    CONSTRUCTION_ACQUISITION_PATH, CONSTRUCTION_HYDRATION_PATH,
    CONSTRUCTION_POLICY_PATH,
))
@pytest.mark.parametrize("mutation", ('foreign-import', 'later-import', 'type-alias'))
def test_construction_guard_binds_complete_defining_module_names(
    path: str, mutation: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Unchanged item bodies cannot qualify substituted surrounding name resolution."""
    source = guard.read(path)
    assert source.count('use super::*;') == 1
    if mutation == 'foreign-import':
        changed = source.replace('use super::*;', 'use crate::alternate_state::*;', 1)
    elif mutation == 'later-import':
        changed = source + '\nuse crate::alternate_state::State;\n'
    else:
        changed = source + '\ntype State = crate::alternate_state::State;\n'
    original_read = guard.read
    monkeypatch.setattr(guard, 'read', lambda target: changed if target == path else original_read(target))
    with pytest.raises(RuntimeError, match='defining module tokens'):
        guard.require_block_start_construction(original_read(STATE_PATH))


FIELDS_LINT = (
    "#[expect(\n    clippy::struct_excessive_bools,\n"
    '    reason = "Independent block journals retain their own completion and refusal observations"\n)]\n'
    "pub struct StateBlockFields<'state> {"
)


@pytest.mark.parametrize("replacement", (
    "#[cfg(any())]\n" + FIELDS_LINT,
    FIELDS_LINT.replace("#[expect(", "#[cfg_attr(any(), expect(", 1).replace(")]\npub", "))]\npub", 1),
    FIELDS_LINT.replace("observations", "observation", 1),
    "pub struct StateBlockFields<'state> {",
), ids=("disabled", "conditional-lint", "changed-reason", "removed-lint"))
def test_construction_fields_owner_tolerates_only_its_reviewed_lint(replacement: str) -> None:
    """The armed State fields owner admits exactly its reviewed lint expectation."""
    source = guard.read(STATE_PATH)
    guard.require_block_start_construction(source)
    assert source.count(FIELDS_LINT) == 1
    with pytest.raises(RuntimeError, match=re.escape(
            f"{STATE_PATH}: start construction changed reviewed item attributes")):
        guard.require_block_start_construction(source.replace(FIELDS_LINT, replacement, 1))


@pytest.mark.parametrize("mutation", (
    "missing_expiry", "missing_enactment", "duplicate", "swapped",
    "wrong_height", "conditional", "late_before_flag", "late_after_execution",
    "missing_sccp_begin", "duplicate_sccp_begin", "sccp_begin_after_enactment",
    "conditional_sccp_begin", "missing_sccp_lapse", "duplicate_sccp_lapse",
    "sccp_lapse_before_enactment", "conditional_sccp_lapse", "foreign_sccp_lapse",
))
def test_block_start_phase_calls_reject_disconnected_or_late_owners(mutation: str) -> None:
    """Valid Rust statement changes cannot disconnect helpers or defer them until after execution."""
    source = guard.read(STATE_PATH)
    guard.require_block_start_phase_call_order(source)
    if mutation == "missing_expiry":
        mutated = source.replace(EXPIRY_CALL, "", 1)
    elif mutation == "missing_enactment":
        mutated = source.replace(ENACTMENT_CALL, "", 1)
    elif mutation == "duplicate":
        mutated = source.replace(ENACTMENT_CALL, ENACTMENT_CALL * 2, 1)
    elif mutation == "swapped":
        mutated = source.replace(EXPIRY_CALL, "PHASE_SWAP", 1).replace(
            ENACTMENT_CALL, EXPIRY_CALL, 1).replace("PHASE_SWAP", ENACTMENT_CALL, 1)
    elif mutation == "wrong_height":
        mutated = source.replace(ENACTMENT_CALL, ENACTMENT_CALL.replace("now_h)", "now_h + 1)"), 1)
    elif mutation == "conditional":
        mutated = source.replace(ENACTMENT_CALL, "if false { " + ENACTMENT_CALL + " }", 1)
    elif mutation == "missing_sccp_begin":
        mutated = source.replace(SCCP_BEGIN_CALL, "", 1)
    elif mutation == "duplicate_sccp_begin":
        mutated = source.replace(SCCP_BEGIN_CALL, SCCP_BEGIN_CALL * 2, 1)
    elif mutation == "sccp_begin_after_enactment":
        mutated = source.replace(SCCP_BEGIN_CALL, "PHASE_SWAP", 1).replace(
            ENACTMENT_CALL, SCCP_BEGIN_CALL, 1).replace("PHASE_SWAP", ENACTMENT_CALL, 1)
    elif mutation == "conditional_sccp_begin":
        mutated = source.replace(SCCP_BEGIN_CALL, "if false { " + SCCP_BEGIN_CALL + " }", 1)
    elif mutation == "missing_sccp_lapse":
        mutated = source.replace(SCCP_LAPSE_CALL, "", 1)
    elif mutation == "duplicate_sccp_lapse":
        mutated = source.replace(SCCP_LAPSE_CALL, SCCP_LAPSE_CALL * 2, 1)
    elif mutation == "sccp_lapse_before_enactment":
        mutated = source.replace(SCCP_LAPSE_CALL, "PHASE_SWAP", 1).replace(
            ENACTMENT_CALL, SCCP_LAPSE_CALL, 1).replace("PHASE_SWAP", ENACTMENT_CALL, 1)
    elif mutation == "conditional_sccp_lapse":
        mutated = source.replace(SCCP_LAPSE_CALL, "if false { " + SCCP_LAPSE_CALL + " }", 1)
    elif mutation == "foreign_sccp_lapse":
        mutated = source.replace(SCCP_LAPSE_CALL, SCCP_LAPSE_CALL.replace("&mut sb", "&mut other"), 1)
    else:
        anchor = ("        sb.start_of_block_effects_applied = true;" if mutation == "late_before_flag"
                  else "\n        let result = after_start(&mut sb, continuation).map_err(StateBlockStartError::Stage)?;")
        assert source.count(anchor) == 1
        mutated = source.replace(ENACTMENT_CALL, "", 1).replace(anchor, anchor + "\n        " + ENACTMENT_CALL, 1)
    assert mutated != source
    with pytest.raises(RuntimeError, match="start phases"):
        guard.require_block_start_phase_call_order(mutated)


@pytest.mark.parametrize("original,replacement", (
    (".private_settlement_lock_expiries", ".private_settlement_lock_counts"),
    (".first_key_value()", ".last_key_value()"),
    ("*expiry < now_h", "*expiry <= now_h"),
    ("let mut expiry = sb.try_transaction()?;", "let mut expiry = sb.try_transaction().unwrap();"),
    ("expiry.apply();", "drop(expiry);"),
    ("*enact_at_height < now_h", "*enact_at_height > now_h"),
    (".get(&now_h)", ".get(&(now_h + 1))"),
    ("drop(enactment);", "enactment.apply();"),
    ("let mut enactment = sb.try_transaction()?;", "let mut enactment = sb.try_transaction().unwrap();"),
    ("let mut failure = sb.try_transaction()?;", "let mut failure = sb.try_transaction().unwrap();"),
    ("failure.apply();", "drop(failure);"),
    ("let due_parliament_certificates = sb", "let _ = sb.world.parliament_attempts.iter();\n        let due_parliament_certificates = sb"),
))
def test_block_start_phase_bodies_reject_changed_height_or_rollback(
    original: str, replacement: str,
) -> None:
    """Both helpers retain exact due selection, actual rollback, and terminal recording."""
    source = guard.read(STATE_PATH)
    guard.require_block_start_enactment_phases(source)
    helpers = guard.section(source,
        "    /// Release expired private locks inside their original block transaction.",
        "    /// Apply scheduled world transitions within their shared transaction.", STATE_PATH)
    assert original in helpers
    mutated = source.replace(helpers, helpers.replace(original, replacement))
    with pytest.raises(RuntimeError, match=STATE_PATH):
        guard.require_block_start_enactment_phases(mutated)



@pytest.mark.parametrize("original,replacement", (
    ("self.acquire_canonical_runtime_block(false)?", "self.acquire_canonical_runtime_block(false).unwrap()"),
    ("self.acquire_canonical_runtime_block(false)?", "self.acquire_canonical_runtime_block(true)?"),
    ("before_start(&mut sb).map_err(StateBlockStartError::Stage)?", "before_start(&mut sb).unwrap()"),
    (EXPIRY_CALL, "Self::apply_block_start_private_settlement_expiry(&mut sb, now_h).unwrap();"),
    (ENACTMENT_CALL, "Self::apply_block_start_parliament_enactments(&mut sb, now_h).unwrap();"),
    (SCCP_BEGIN_CALL, "crate::smartcontracts::isi::sccp::hook::begin_block(&mut sb).unwrap();"),
    (SCCP_LAPSE_CALL,
     "crate::smartcontracts::isi::sccp::pause_lifecycle::lapse_after_enactments(&mut sb).unwrap();"),
    ("\n        let result = after_start(&mut sb, continuation).map_err(StateBlockStartError::Stage)?", "\n        let result = after_start(&mut sb, continuation).unwrap()"),
    ("StateBlockStartError::Policy(error.clone())", "StateBlockStartError::Policy(foreign_error)"),
    ("return Err(StateBlockStartError::Policy(error.clone()));",
     "return Err(StateBlockStartError::Policy(String::new()));"),
    ("if let Some(Err(error)) = &sb.fastpq_source_quota {",
     "if let Some(Err(error)) = &sb.fastpq_source_quota && false {"),
))
def test_block_start_admission_and_stage_refusals_remain_typed(
    original: str, replacement: str,
) -> None:
    """Local history admission precedes original effects; callback errors retain their class."""
    source = guard.read(STATE_PATH)
    guard.require_block_start_phase_call_order(source)
    constructor = guard.section(source,
        "    fn block_with_owned_start_stages<'state, E: std::fmt::Debug, T, R>(",
        "    /// Release expired private locks inside their original block transaction.", STATE_PATH)
    assert constructor.count(original) == 1
    mutated = source.replace(constructor, constructor.replace(original, replacement, 1), 1)
    with pytest.raises(RuntimeError, match="start phases"):
        guard.require_block_start_phase_call_order(mutated)


@pytest.mark.parametrize("mutation", (
    "foreign_policy", "foreign_reason", "misclassified_policy", "callback_before_refusal",
    "callback_inside_refusal", "removed_refusal", "relabelled_local_refusal",
    "relabelled_privacy_limit_refusal",
))
def test_block_start_intrinsic_policy_refuses_before_either_callback(mutation: str) -> None:
    """Invalid retained policy cannot authorize callbacks or absorb a local resource refusal."""
    source = guard.read(STATE_PATH)
    guard.require_block_start_phase_call_order(source)
    declaration = "fn block_with_owned_start_stages_with_carrier<'state, E: std::fmt::Debug, T, R>("
    item = guard.rust_item(source, declaration, STATE_PATH)
    branch = guard.rust_item(item, "if let Some(Err(error)) = &sb.fastpq_source_quota", STATE_PATH)
    before = "let continuation = before_start(&mut sb).map_err(StateBlockStartError::Stage)?;"
    assert item.count(before) == 1
    if mutation == "foreign_policy":
        changed = item.replace("&sb.fastpq_source_quota", "&foreign.fastpq_source_quota", 1)
    elif mutation == "foreign_reason":
        changed = item.replace("StateBlockStartError::Policy(error.clone())",
                               "StateBlockStartError::Policy(foreign_error)", 1)
    elif mutation == "misclassified_policy":
        changed = item.replace("StateBlockStartError::Policy(error.clone())",
                               "StateBlockStartError::ExecutionDeferred(error.clone())", 1)
    elif mutation == "callback_before_refusal":
        changed = item.replace(before, "", 1).replace(branch, before + branch, 1)
    elif mutation == "callback_inside_refusal":
        changed = item.replace(branch, branch.replace(
            "return Err(", before + "after_start(&mut sb, continuation)?; return Err(", 1), 1)
    elif mutation == "removed_refusal":
        changed = item.replace(branch, "", 1)
    else:
        # DA hydration and due privacy limits each keep their local deferral class.
        refusal = ("DaIndexHydrationError" if mutation == "relabelled_local_refusal"
                   else "crate::execution_attempt::ExecutionAttemptError")
        original = (refusal + "::Deferred(original) => {\n"
                    "                    StateBlockStartError::ExecutionDeferred(original)")
        assert item.count(original) == 1
        changed = item.replace(original, original.replace(
            "StateBlockStartError::ExecutionDeferred(original)",
            "StateBlockStartError::Policy(original.to_string())", 1), 1)
    assert changed != item
    with pytest.raises(RuntimeError, match="start phases"):
        guard.require_block_start_phase_call_order(source.replace(item, changed, 1))


def test_production_checker_requires_the_extracted_start_phase_call(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A disconnected intact helper fails the real full checker entrypoint."""
    original_read = guard.read
    source = original_read(STATE_PATH)
    mutated = source.replace(ENACTMENT_CALL, "", 1)
    monkeypatch.setattr(guard, "read", lambda path: mutated if path == STATE_PATH else original_read(path))
    with pytest.raises(RuntimeError, match="start phases"):
        guard.main()



def test_parliament_direct_event_return_preserves_projection_before_drain() -> None:
    """The committed carrier's original preparation still owns the sole event drain."""
    guard.require_parliament_event_capture(guard.read(STATE_PATH))
    body = ast.parse(inspect.getsource(guard.main))
    calls = [node.func.id for node in ast.walk(body)
             if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)]
    assert calls.count("require_parliament_event_capture") == 1


EVENT_PREPARATION = "    fn prepare_carrier_publication_events("
EVENT_CARRIER = "    fn apply_without_execution_inner("
EVENT_PRODUCTION = "    pub(crate) fn apply_without_execution_with_sumeragi_commit("


@pytest.mark.parametrize("declaration,original,replacement", (
    (EVENT_PRODUCTION, "authorization.map(|()| events)", "Ok(events)"),
    (EVENT_PRODUCTION, "committee, Some(output)", "committee, None"),
    (EVENT_PRODUCTION, "block, certificate, |state, output|", "block, other, |state, output|"),
    (EVENT_CARRIER, "block.as_ref(), topology, output", "block.as_ref(), topology, None"),
    (EVENT_CARRIER, "return (Vec::new(), Err(error));", "return (Vec::new(), Ok(()));"),
    (EVENT_CARRIER, "Err(error) => return (Vec::new(), Err(error)),",
     "Err(error) => Vec::new(),"),
))
@pytest.mark.parametrize("decoy", ("", "/* {original} */", 'let _ = "{original}";'))
def test_carrier_events_keep_original_authorization_and_preparation_refusals(
    declaration: str, original: str, replacement: str, decoy: str,
) -> None:
    """Only live propagation in the original carrier can authorize its events."""
    source = guard.read(STATE_PATH)
    body = guard.rust_item(source, declaration, STATE_PATH)
    assert body.count(original) == 1
    changed = body.replace(original, decoy.format(original=original) + replacement, 1)
    with pytest.raises(RuntimeError, match=STATE_PATH):
        guard.require_parliament_event_capture(source.replace(body, changed, 1))


@pytest.mark.parametrize("mutation", (
    "early_drain", "substituted_return", "missing_projection", "foreign_carrier",
    "disconnected_preparation", "caller_drain",
))
def test_parliament_event_capture_rejects_early_drain_or_lost_projection(mutation: str) -> None:
    """No second drain, replacement result, foreign carrier or omitted projection is accepted."""
    source = guard.read(STATE_PATH)
    guard.require_parliament_event_capture(source)
    if mutation in ("disconnected_preparation", "caller_drain"):
        capture = guard.rust_item(source, EVENT_CARRIER, STATE_PATH)
        if mutation == "disconnected_preparation":
            changed = capture.replace(
                "self.prepare_carrier_publication_events(block.as_ref().header())",
                "Ok(self.world.take_external_events())", 1)
        else:
            changed = capture.replace(
                "        (events, Ok(()))",
                "        let _ = self.world.take_external_events();\n        (events, Ok(()))", 1)
    else:
        capture = guard.rust_item(source, EVENT_PREPARATION, STATE_PATH)
        if mutation == "early_drain":
            changed = capture.replace(
                "let parliament_transitions = self",
                "let _ = self.world.take_external_events();\n"
                "            let parliament_transitions = self", 1)
        elif mutation == "substituted_return":
            changed = capture.replace(
                "Ok(self.world.take_external_events())", "Ok(Vec::new())", 1)
        elif mutation == "missing_projection":
            changed = capture.replace(
                ".extend(parliament_transitions);", ".extend(Vec::new());", 1)
        else:
            changed = capture.replace("if header != self._curr_block {", "if false {", 1)
    assert changed != capture
    with pytest.raises(RuntimeError, match=STATE_PATH):
        guard.require_parliament_event_capture(source.replace(capture, changed, 1))


def test_prepared_parliament_commit_publication_baseline_and_entrypoint() -> None:
    """The actual prepared commit path and production checker share the same gate."""
    guard.require_parliament_commit_publication(guard.read(STATE_PATH))
    body = ast.parse(inspect.getsource(guard.main))
    calls = [node.func.id for node in ast.walk(body)
             if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)]
    assert calls.count("require_parliament_commit_publication") == 1


def _replace_propagated_refusal(commit: str, call: str, anchor: str) -> str:
    """Unwrap the first propagated refusal after one call, whatever its layout."""
    start = commit.index(call)
    refusal = commit.index(anchor, commit.index("TransactionsBlockError::ExecutionDeferred(reason)", start))
    return commit[:refusal] + anchor.replace("?", ".unwrap()") + commit[refusal + len(anchor):]


# The retained World is validated by these three calls, in this order.
WORLD_VALIDATION_STAGES = {
    "policy": "world_commit::PreparedWorldCommit::validate_prepared_policy_transition(world)",
    "live": "world_commit::PreparedWorldCommit::validate_prepared_musubi_live(",
    "universal": "world_commit::PreparedWorldCommit::validate_prepared_musubi_universal(",
}
WORLD_VALIDATION_REFUSAL = "retained World validation must propagate refusal before publication"
WORLD_VALIDATION_SUCCESS = "retained World validation success must stay with its original stage"


@pytest.mark.parametrize("mutation", (
    "world_refusal", "world_policy_validation_refusal", "world_live_validation_refusal",
    "world_universal_validation_refusal", "world_validation_after_tiered_capture",
    "world_validation_before_freeze", "repeat_guard_pruning", "ignore_guard_retention",
    "foreign_world_effects", "shadowed_world_effects", "geometry_refusal", "world_drop", "hash_drop", "swapped_commits",
    "writer_removed", "generation_removed", "writer_early_drop", "conditional_world",
    "conditional_transitions", "transitions_after_snapshot",
    "replay_prevalidation", "authenticated_replay", "transitions_outside_replay_guard",
    "gauges_inside_replay_guard",
    "duplicate_publisher", "early_telemetry", "missing_cfg",
    "hash_prepare_refusal", "commit_lock_early_drop", "commit_lock_after_prepare",
    "state_commit_unlock_before_publication", "effect_owner_declared_after_commit_lock",
))
def test_prepared_commit_rejects_refusal_publication_or_replay_regressions(
    mutation: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Complete statements cannot bypass refusal, publish early or recount historical replay."""
    state = guard.read(STATE_PATH)
    guard.require_parliament_commit_publication(state)
    commit = guard.read(PUBLICATION_PATH)
    telemetry_start = commit.index('        #[cfg(feature = "telemetry")]\n        {\n',
                                   commit.index("pending_public_lane_slash_observability.iter()"))
    telemetry_end = commit.index("        // Run the retained persistence plan", telemetry_start)
    telemetry = commit[telemetry_start:telemetry_end]
    transition = (
        "state_ref\n                        .telemetry\n"
        "                        .record_committed_parliament_transition(transition, no_result_kind);"
    )
    changed = commit
    if mutation == "world_refusal":
        changed = _replace_propagated_refusal(
            commit, "world_commit::PreparedWorldCommit::prepare_overlay_mutations(", "})?")
    elif mutation == "repeat_guard_pruning":
        changed = commit.replace("if world_effects.is_none() && this.execution_output_plan.is_none() {",
                                 "if this.execution_output_plan.is_none() {", 1)
    elif mutation == "ignore_guard_retention":
        changed = commit.replace("this.prune_expired_axt_guards(current_axt_slot, axt_replay_retention_slots);",
                                 "this.prune_expired_axt_guards(current_axt_slot, 0);", 1)
    elif mutation in ("world_policy_validation_refusal", "world_live_validation_refusal",
                      "world_universal_validation_refusal"):
        stage = mutation.removeprefix("world_").removesuffix("_validation_refusal")
        call = WORLD_VALIDATION_STAGES[stage]
        assert commit.count(call) == 1
        changed = _replace_propagated_refusal(commit, call, ")?;")
    elif mutation in ("world_validation_after_tiered_capture", "world_validation_before_freeze"):
        # Move one complete block; every validation statement itself stays intact.
        moved, anchor = {
            "world_validation_after_tiered_capture": (
                "        if tiered_snapshot.is_none() {", WORLD_VALIDATION_STAGES["policy"]),
            "world_validation_before_freeze": (
                "        if !*fields_frozen {", "        if !*effects_captured {"),
        }[mutation]
        block = guard.rust_item(commit, moved, PUBLICATION_PATH) + "\n"
        assert commit.count(block) == 1 and commit.count(anchor) == 1
        changed = commit.replace(block, "", 1).replace(anchor, block + anchor, 1)
    elif mutation == "foreign_world_effects":
        original = "*world_effects = Some(effects);"
        assert commit.count(original) == 1
        changed = commit.replace(original,
                                 "/* " + original + " */ *world_effects = Some(other_effects);", 1)
    elif mutation == "shadowed_world_effects":
        original = "*world_effects = Some(effects);"
        assert commit.count(original) == 1
        changed = commit.replace(original,
                                 "let effects = replacement_effects;\n            " + original, 1)
    elif mutation == "geometry_refusal":
        geometry = guard.section(commit, "if let Err(error) = geometry.apply(geometry_lease.lease()) {",
                                 "autoscale_start.elapsed()", STATE_PATH)
        assert geometry.count("return Err(TransactionsBlockError::from(error));") == 1
        changed = commit.replace(geometry,
                                 geometry.replace("return Err(TransactionsBlockError::from(error));", "", 1), 1)
    elif mutation == "hash_prepare_refusal":
        anchor = guard.section(commit, "            block_hashes\n                .try_prepare_publication()",
                               "            world\n                .try_prepare_frozen_publication()", PUBLICATION_PATH)
        anchor = "            block_hashes\n                .try_prepare_publication()" + anchor
        assert commit.count(anchor) == 1
        changed = commit.replace(anchor, "block_hashes.try_prepare_publication().unwrap();", 1)
    elif mutation == "commit_lock_early_drop":
        changed = commit.replace("        drop(_state_commit_lock);", "", 1).replace(
            "            world.publish_prepared();",
            "            drop(_state_commit_lock);\n            world.publish_prepared();", 1)
    elif mutation == "commit_lock_after_prepare":
        changed = commit.replace("        let _state_commit_lock = commit_fence.lock();", "", 1).replace(
            "            *tiered_snapshot = Some(tiered_publication::PreparedTieredSnapshot::prepare(",
            "        let _state_commit_lock = commit_fence.lock();\n"
            "            *tiered_snapshot = Some(tiered_publication::PreparedTieredSnapshot::prepare(", 1)
    elif mutation == "state_commit_unlock_before_publication":
        changed = commit.replace("        drop(_state_commit_lock);", "", 1).replace(
            "            transactions.publish_prepared();",
            "            drop(_state_commit_lock);\n            transactions.publish_prepared();", 1)
    elif mutation == "effect_owner_declared_after_commit_lock":
        owner = "effect_cleanup: effect_publication::StateEffectLocks::new(state),"
        fence = "commit_fence: state.state_commit_lock.defer_notifications(),"
        changed = commit.replace(owner, "", 1).replace(fence, fence + "\n            " + owner, 1)
    elif mutation == "world_drop":
        changed = commit.replace("world.publish_prepared();", "drop(world);", 1)
    elif mutation == "hash_drop":
        changed = commit.replace("block_hashes.publish_prepared();", "drop(block_hashes);", 1)
    elif mutation == "swapped_commits":
        changed = commit.replace("world.publish_prepared();", "SWAP_COMMIT", 1).replace(
            "block_hashes.publish_prepared();", "world.publish_prepared();", 1).replace(
                "SWAP_COMMIT", "block_hashes.publish_prepared();", 1)
    elif mutation in ("writer_removed", "generation_removed", "writer_early_drop", "conditional_world"):
        preparation = guard.rust_item(commit, "        if prepared_geometry.is_some() {", PUBLICATION_PATH)
        tail = commit[commit.index(preparation) + len(preparation):]
        publication = guard.rust_item(
            tail, "        {\n            let state_write_lock_wait_start", PUBLICATION_PATH)
        if mutation == "writer_removed":
            replacement = publication.replace("let _state_write_lock = write_fence.lock();", "", 1)
        elif mutation == "generation_removed":
            replacement = publication.replace("let _view_generation = publication_notice.begin();", "", 1)
        elif mutation == "writer_early_drop":
            replacement = publication.replace("transactions.publish_prepared();",
                "drop(_state_write_lock);\n            transactions.publish_prepared();", 1)
        else:
            replacement = publication.replace("world.publish_prepared();",
                                              "if false { world.publish_prepared(); }", 1)
        changed = commit.replace(publication, replacement, 1)
    elif mutation == "replay_prevalidation":
        old = "let telemetry_origin = this\n            .committed_telemetry_origin()\n            .map_err(|_| TransactionsBlockError::WorldCommitPreparation)?;"
        assert commit.count(old) == 1
        changed = commit.replace(old,
                                "let telemetry_origin = crate::sumeragi::executor::CommitTelemetryOrigin::Forward;", 1)
    elif mutation == "authenticated_replay":
        old = "if telemetry_origin == crate::sumeragi::executor::CommitTelemetryOrigin::Forward {"
        assert telemetry.count(old) == 1
        changed = commit.replace(telemetry, telemetry.replace(old, "if true {", 1), 1)
    elif mutation == "transitions_outside_replay_guard":
        declaration = "            if telemetry_origin == crate::sumeragi::executor::CommitTelemetryOrigin::Forward {"
        original = guard.rust_item(telemetry, declaration, PUBLICATION_PATH)
        assert original.endswith("}")
        moved = original.removeprefix(declaration).removesuffix("}")
        changed = commit.replace(telemetry, telemetry.replace(original, moved, 1), 1)
    elif mutation == "gauges_inside_replay_guard":
        boundary = "                }\n            }\n            if let Some(counts)"
        assert telemetry.count(boundary) == 1
        citizen = guard.rust_item(telemetry, "            if let Some(citizens_total)", PUBLICATION_PATH)
        moved = telemetry.replace(boundary, "                }\n            if let Some(counts)", 1)
        moved = moved.replace(citizen, citizen + "\n            }", 1)
        changed = commit.replace(telemetry, moved, 1)
    elif mutation in ("conditional_transitions", "missing_cfg", "duplicate_publisher"):
        assert telemetry.count(transition) == 1
        old, new = {
            "conditional_transitions": (transition, "if false {\n" + transition + "\n}"),
            "missing_cfg": ('#[cfg(feature = "telemetry")]', ""),
            "duplicate_publisher": (transition, transition + "\n" + transition),
        }[mutation]
        changed = commit.replace(telemetry, telemetry.replace(old, new, 1), 1)
    elif mutation == "transitions_after_snapshot":
        changed = commit.replace(telemetry, "", 1).replace(
            "        drop(_state_commit_lock);", telemetry + "        drop(_state_commit_lock);", 1)
    else:
        changed = commit.replace(telemetry, "", 1).replace(
            "        let _state_commit_lock = commit_fence.lock();", telemetry + "        let _state_commit_lock = commit_fence.lock();", 1)
    assert changed != commit
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda path:
                        changed if path == PUBLICATION_PATH else original_read(path))
    message = PUBLICATION_PATH
    if "_validation_" in mutation:
        # The validation gate itself must refuse, not a later publication check.
        message += ": " + WORLD_VALIDATION_REFUSAL
    with pytest.raises(RuntimeError, match=re.escape(message)):
        guard.require_parliament_commit_publication(state)


LIVE_VALIDATION = "        if !*musubi_live_validated {"
UNIVERSAL_VALIDATION = "        if !*musubi_validated {"


@pytest.mark.parametrize("original,replacement", (
    ("            *musubi_validated = true;", "            *musubi_validated\n                = true;"),
    (UNIVERSAL_VALIDATION,
     "        // A note quoting `*musubi_validated = true;` grants nothing.\n" + UNIVERSAL_VALIDATION),
    (LIVE_VALIDATION, "        /* musubi_live_validated: true, */\n" + LIVE_VALIDATION),
))
def test_retained_world_validation_accepts_layout_and_comment_changes(
    original: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Only live code is bound: layout and commentary are not validation owners."""
    publication = guard.read(PUBLICATION_PATH)
    assert publication.count(original) == 1
    changed = publication.replace(original, replacement, 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda path:
                        changed if path == PUBLICATION_PATH else original_read(path))
    guard.require_parliament_commit_publication(guard.read(STATE_PATH))


@pytest.mark.parametrize("stage,original,replacement,message", (
    # No stage can be removed, disabled, or run another stage's validator.
    (None, WORLD_VALIDATION_STAGES["policy"],
     "Ok::<(), crate::execution_attempt::ExecutionAttemptError<String>>(())", WORLD_VALIDATION_REFUSAL),
    (LIVE_VALIDATION, None, "", WORLD_VALIDATION_REFUSAL),
    (UNIVERSAL_VALIDATION, None, "", WORLD_VALIDATION_REFUSAL),
    (LIVE_VALIDATION, "if !*musubi_live_validated {", "if false {", WORLD_VALIDATION_REFUSAL),
    (UNIVERSAL_VALIDATION, "if !*musubi_validated {", "if false {", WORLD_VALIDATION_REFUSAL),
    (UNIVERSAL_VALIDATION, WORLD_VALIDATION_STAGES["universal"], WORLD_VALIDATION_STAGES["live"],
     WORLD_VALIDATION_REFUSAL),
    # Every stage reads the frozen original World and the State's own pool.
    (None, WORLD_VALIDATION_STAGES["policy"],
     WORLD_VALIDATION_STAGES["policy"].replace("(world)", "(other_world)"), WORLD_VALIDATION_REFUSAL),
    (LIVE_VALIDATION, "                world,", "                other_world,", WORLD_VALIDATION_REFUSAL),
    (UNIVERSAL_VALIDATION, "&state_ref.ivm_execution_budget(),",
     "&other_state.ivm_execution_budget(),", WORLD_VALIDATION_REFUSAL),
    # Rejection and local deferral keep their original distinct types.
    (LIVE_VALIDATION, "TransactionsBlockError::ExecutionDeferred(reason)",
     "TransactionsBlockError::WorldCommitPreparation", WORLD_VALIDATION_REFUSAL),
    (UNIVERSAL_VALIDATION, "TransactionsBlockError::WorldCommitPreparation",
     "TransactionsBlockError::ExecutionDeferred(Default::default())", WORLD_VALIDATION_REFUSAL),
    # Only a stage's own completed success may skip that same stage.
    (UNIVERSAL_VALIDATION, "if !*musubi_validated {", "if !*musubi_live_validated {",
     WORLD_VALIDATION_REFUSAL),
    (LIVE_VALIDATION, "*musubi_live_validated = true;", "*musubi_validated = true;",
     WORLD_VALIDATION_REFUSAL),
    (UNIVERSAL_VALIDATION, "            " + WORLD_VALIDATION_STAGES["universal"],
     "            *musubi_validated = true;\n            " + WORLD_VALIDATION_STAGES["universal"],
     WORLD_VALIDATION_REFUSAL),
    # Outside its stage a success marker is constructed false and never granted.
    (None, "            musubi_live_validated: false,", "            musubi_live_validated: true,",
     WORLD_VALIDATION_SUCCESS),
    (None, "            musubi_validated: false,", "            musubi_validated: true,",
     WORLD_VALIDATION_SUCCESS),
    (None, "original.musubi_live_validated = false;", "original.musubi_live_validated = true;",
     WORLD_VALIDATION_SUCCESS),
    (None, "original.musubi_validated = false;", "original.musubi_validated = true;",
     WORLD_VALIDATION_SUCCESS),
    (None, "        if original.published {",
     "        original.musubi_validated = true;\n        if original.published {",
     WORLD_VALIDATION_SUCCESS),
    (None, "        if !*fields_frozen {",
     "        *musubi_validated |= world_cut.is_some();\n        if !*fields_frozen {",
     WORLD_VALIDATION_SUCCESS),
    (None, "            musubi_live_validated,\n            musubi_validated,",
     "            musubi_live_validated: musubi_validated,\n"
     "            musubi_validated: musubi_live_validated,", WORLD_VALIDATION_SUCCESS),
    (None, "        .advance_for_publication()?;", "        .advance_for_publication().ok();",
     WORLD_VALIDATION_REFUSAL),
    (None, "        if musubi_group_read.as_ref().is_none_or(|plan| !plan.retired) {",
     "        if false {", WORLD_VALIDATION_REFUSAL),
))
@pytest.mark.parametrize("decoy", ("", "/* {original} */"))
def test_retained_world_validation_keeps_each_original_stage_and_success_owner(
    stage: str | None, original: str | None, replacement: str, message: str, decoy: str,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Only three live stages on the frozen original World admit its publication."""
    state = guard.read(STATE_PATH)
    guard.require_parliament_commit_publication(state)
    publication = guard.read(PUBLICATION_PATH)
    body = publication if stage is None else guard.rust_item(publication, stage, PUBLICATION_PATH)
    original = body if original is None else original
    assert body.count(original) == 1 and publication.count(body) == 1
    changed = publication.replace(
        body, body.replace(original, decoy.format(original=original) + replacement, 1), 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda path:
                        changed if path == PUBLICATION_PATH else original_read(path))
    with pytest.raises(RuntimeError, match=re.escape(f"{PUBLICATION_PATH}: {message}")):
        guard.require_parliament_commit_publication(state)


@pytest.mark.parametrize("original,replacement", (
    ("        self.try_publish_with_queue_fees(None)\n    }",
     "        self.try_publish_with_queue_fees(None).discard()\n    }"),
    ("self.try_publish().into_result()", "Ok(())"),
    (".unwrap_or_else(|| StatePublication::new(self.state_ref, self.pipeline.state_capture))",
     ".unwrap_or_else(|| StatePublication::new(other_state, self.pipeline.state_capture))"),
    ("            self.publication = Some(original);\n"
     "            return StatePublicationOutcome::RecoveryRequired(",
     "            return StatePublicationOutcome::RecoveryRequired("),
    ("if original.published {", "if false {"),
    ("self.attempt_original_publication(&mut original, fees)",
     "self.attempt_original_publication(&mut replacement, fees)"),
    ("self.recover_original_publication_fields();", ""),
    ("self.retire_original_publication_notices();", ""),
    ("self.publication = Some(original);\n        if terminal {",
     "self.publication = None;\n        if terminal {"),
    ("*published = true;", "*published = false;"),
    ("let tip = keyed_cut.as_ref().map(|cut| cut.tip);", "let tip = None;"),
))
def test_retained_publication_rejects_substituted_or_repeated_owners(
    original: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Both entrypoints reuse the exact original owner and publish its metrics once."""
    state = guard.read(STATE_PATH)
    guard.require_parliament_commit_publication(state)
    publication = guard.read(PUBLICATION_PATH)
    assert publication.count(original) == 1
    changed = publication.replace(original, replacement, 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda path:
                        changed if path == PUBLICATION_PATH else original_read(path))
    with pytest.raises(RuntimeError, match=PUBLICATION_PATH):
        guard.require_parliament_commit_publication(state)


@pytest.mark.parametrize("original,replacement", (
    ("mod publication;", "mod other_publication;"),
    ("publication: Option<publication::StatePublication<'state>>",
     "publication: Option<OtherPublication<'state>>"),
))
def test_state_binds_its_retained_publication_module(original: str, replacement: str) -> None:
    """A correct detached module cannot stand in for the actual State publisher."""
    source = guard.read(STATE_PATH)
    assert source.count(original) == 1
    with pytest.raises(RuntimeError, match=STATE_PATH):
        guard.require_parliament_commit_publication(source.replace(original, replacement, 1))


@pytest.mark.parametrize("path,original,replacement", (
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "instance: source.instance(),", "instance: foreign.instance(),"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "height: source.height(),", "height: foreign.height(),"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "block_hash: source.block_hash(),", "block_hash: foreign.block_hash(),"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "epoch: **epoch,", "epoch: *foreign_epoch,"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "params: *params,", "params: foreign_params,"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "committee_digest: committee_digest(committee),", "committee_digest: foreign_digest,"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "writer.write_all(iroha_sumeragi::preimage::TAG_COMMITTEE)?;", "writer.write_all(b\"foreign domain\")?;"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "u32::try_from(committee.n())", "u32::try_from(0)"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "u16::try_from(bytes.len())", "u16::try_from(0)"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "if let Err(error) = self.retire_completed_replay(block, qc)",
     "if let Err(error) = self.retire_completed_replay(other_block, qc)"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "if let PublicationError::RecoveryRequired(reason) = &error",
     "if let PublicationError::Retryable(reason) = &error"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "self.recovery = Some(reason.clone());", "self.recovery = None;"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "return Err(error);", "return Ok(());"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     ".prepare_with_origin(block, qc, CommitTelemetryOrigin::HistoricalReplay)",
     ".prepare_with_origin(block, qc, CommitTelemetryOrigin::Forward)"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "live.telemetry_origin != Some(CommitTelemetryOrigin::HistoricalReplay)", "false"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "self.source != ReplaySource::capture(block.source())", "false"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "self.payload != Hash::new(block.payload().as_slice())", "false"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "self.qc != qc", "false"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs",
     "preparation::encoding_failure(&error)",
     "PublicationError::Retryable(error.to_string())"),
    ("crates/iroha_core/src/sumeragi/executor.rs",
     "mod replay;", "#[cfg(test)]\nmod replay;"),
    ("crates/iroha_core/src/sumeragi/executor.rs",
     "self.call(|reply| Request::Replay(block.clone(), commit_qc.clone(), reply))",
     "self.call(|reply| Request::Commit(block.clone(), commit_qc.clone(), reply))"),
    ("crates/iroha_core/src/sumeragi/executor.rs",
     "let result = self.replay(&block, &qc);",
     "let result = self.commit(&block, &qc);"),
    ("crates/iroha_core/src/sumeragi/executor.rs",
     "drop((block, qc));", ""),
    ("crates/iroha_core/src/sumeragi/executor.rs",
     "drop((block, qc));\n                let _ = reply.send(result);",
     "let _ = reply.send(result);\n                drop((block, qc));"),
    ("crates/iroha_core/src/sumeragi/executor.rs",
     "&& pending.telemetry_origin == origin", ""),
    ("crates/iroha_core/src/sumeragi/executor.rs",
     "return if pending.matches(self.live.as_ref(), block, qc)",
     "return if pending.matches(None, block, qc)"),
    ("crates/iroha_core/src/sumeragi/executor.rs",
     "|original| original != origin", "|original| false"),
    ("crates/iroha_core/src/sumeragi/executor.rs",
     '.expect("original prepared telemetry origin")',
     ".unwrap_or(CommitTelemetryOrigin::Forward)"),
    ("crates/iroha_core/src/sumeragi/startup.rs",
     "Some(_) => super::executor::CommitTelemetryOrigin::HistoricalReplay",
     "Some(_) => super::executor::CommitTelemetryOrigin::Forward"),
    ("crates/iroha_core/src/state/output_seal.rs",
     "finalized.authorized.native_execution.telemetry_origin()",
     "crate::sumeragi::executor::CommitTelemetryOrigin::Forward"),
    ("crates/iroha_core/src/sumeragi/executor.rs",
     "if !certificate.admitted_to(&self.state.ivm_execution_budget())", "if false"),
    ("crates/iroha_core/src/sumeragi/executor.rs",
     'self.recovery = Some("prepared certificate lost its original pool custody".into());',
     "self.recovery = None;"),
))
def test_parliament_replay_origin_retains_actual_authenticated_execution(
    path: str, original: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Replay classification cannot be manufactured, overwritten, or detached from finality."""
    state = guard.read(STATE_PATH)
    guard.require_parliament_commit_publication(state)
    source = guard.read(path)
    assert original in source
    changed = source.replace(original, replacement)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda target:
                        changed if target == path else original_read(target))
    with pytest.raises(RuntimeError, match=path):
        guard.require_parliament_commit_publication(state)


@pytest.mark.parametrize("path,declaration,original,replacement", (
    ("crates/iroha_core/src/sumeragi/executor.rs", "    pub fn replay(",
     "-> Result<(), PublicationError>", "-> Result<(), String>"),
    ("crates/iroha_core/src/sumeragi/executor.rs", "    pub fn replay(",
     "require_body_admission(block, &self.execution_budget)?;", ""),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs", "    fn retire_completed_replay(",
     "        if !certificate.admitted_to(&self.state.ivm_execution_budget()) {\n"
     "            return Err(invalid(\n"
     '                "published replay certificate lost original pool custody",\n'
     "            ));\n        }", ""),
    ("crates/iroha_core/src/sumeragi/executor.rs", "    pub fn replay(",
     "require_body_admission(block, &self.execution_budget)?;",
     "require_body_admission(block, &self.execution_budget).map_err(|error| error.to_string())?;"),
    ("crates/iroha_core/src/sumeragi/executor/replay.rs", "    fn retire_completed_replay(",
     '.ok_or_else(|| invalid("published replay lost its certificate"))?;',
     '.ok_or_else(|| invalid("published replay lost its certificate"))'
     '.map_err(|error| error.to_string())?;'),
    ("crates/iroha_core/src/sumeragi/executor.rs", "    pub fn replay(",
     ".unwrap_or_else(|| Err(control::stopped()))",
     ".unwrap_or_else(|| Err(control::stopped())).map_err(|error| error.to_string())"),
    ("crates/iroha_core/src/sumeragi/executor.rs", "    pub fn replay(",
     ".unwrap_or_else(|| Err(control::stopped()))", ".unwrap_or(Ok(()))"),
))
def test_replay_dispatch_preserves_typed_admission_and_channel_refusal(
    path: str, declaration: str, original: str, replacement: str,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Original bodies and captured certificates retain serialized typed refusals."""
    state = guard.read(STATE_PATH)
    guard.require_parliament_commit_publication(state)
    source = guard.read(path)
    original_item = guard.rust_item(source, declaration, path)
    assert original_item.count(original) == 1
    changed = source.replace(
        original_item, original_item.replace(original, replacement, 1), 1,
    )
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda target:
                        changed if target == path else original_read(target))
    message = path
    if declaration == "    fn retire_completed_replay(":
        message += ": original replay certificate must retain pool custody and typed recovery before retirement"
    with pytest.raises(RuntimeError, match=re.escape(message)):
        guard.require_parliament_commit_publication(state)


@pytest.mark.parametrize("original,replacement", (
    ("StatePublication::new(self.state_ref, self.pipeline.state_capture)",
     "StatePublication::new(self.state_ref, self.state_ref.pipeline.state_capture)"),
    ("StatePublication::new(self.state_ref, self.pipeline.state_capture)",
     "StatePublication::new(foreign_state, self.pipeline.state_capture)"),
    ("StatePublication::new(self.state_ref, self.pipeline.state_capture)",
     "StatePublication::new(self.state_ref, Default::default())"),
    ("Self {\n            capture_policy,", "Self {\n            capture_policy: Default::default(),"),
    ("\n        capture_policy: iroha_config::parameters::actual::StateCapture,",
     "\n        capture_policy: ForeignPolicy,"),
    (".unwrap_or_else(|| StatePublication::new(self.state_ref, self.pipeline.state_capture))",
     ".map(|_| StatePublication::new(self.state_ref, self.pipeline.state_capture))"
     ".unwrap_or_else(|| StatePublication::new(self.state_ref, self.pipeline.state_capture))"),
    ("state: state_ref,\n            world: &mut *world,", "state: foreign_state,\n            world: &mut *world,"),
    ("world: &mut *world,\n            group: &mut *musubi_group_read,",
     "world: foreign_world,\n            group: &mut *musubi_group_read,"),
    ("group: &mut *musubi_group_read,", "group: foreign_group,"),
    ("policy: *capture_policy,", "policy: Default::default(),"),
    ("generation: current_generation,", "generation: foreign_generation,"),
    (".advance_for_publication()?;", ".advance_for_publication().ok();"),
    ("        // This prefix is deliberately not cached:",
     "        let capture_policy = &iroha_config::parameters::actual::StateCapture::default();\n"
     "        // This prefix is deliberately not cached:"),
    ("        // This prefix is deliberately not cached:",
     "        let current_generation = 0;\n        // This prefix is deliberately not cached:"),
    ("        // This prefix is deliberately not cached:",
     "        let world = foreign_world;\n        // This prefix is deliberately not cached:"),
    ("        // This prefix is deliberately not cached:",
     "        let musubi_group_read = foreign_group;\n        // This prefix is deliberately not cached:"),
    ("let state_ref = this.state_ref;", "let state_ref = foreign_state;"),
    ('} = this.fields.as_mut().expect("original executing State");',
     '} = foreign.fields.as_mut().expect("original executing State");'),
    ('} = this.fields.as_mut().expect("original publication fields");',
     '} = foreign.fields.as_mut().expect("original publication fields");'),
    ("            world,\n            block_hashes,\n",
     "            world: foreign_world,\n            block_hashes,\n"),
    ("if musubi_group_read.as_ref().is_none_or(|plan| !plan.retired)", "if false"),
    ("if musubi_group_read.as_ref().is_none_or(|plan| !plan.retired) {\n"
     "            return Err(TransactionsBlockError::SnapshotObservationChanged);",
     "if musubi_group_read.as_ref().is_none_or(|plan| !plan.retired) {\n"
     "            return Ok(());"),
    ("state_ref.runtime_checkpoint_capture.prepare(this)?",
     "state_ref.runtime_checkpoint_capture.prepare(foreign)?"),
    ("state_ref.runtime_checkpoint_capture.prepare(this)?",
     "state_ref.runtime_checkpoint_capture.prepare(this).ok()"),
    ("if !*runtime_checkpoint_prepared {", "if false {"),
    ("        if keyed_cut.is_none()\n            && let Some(execution) = &this.keyed_execution\n        {",
     "        if keyed_cut.is_none()\n            && let Some(execution) = &foreign.keyed_execution\n        {"),
    ("*runtime_checkpoint_prepared = true;", "*runtime_checkpoint_prepared = false;"),
    ("if let Some(checkpoint) = runtime_checkpoint.as_ref() {",
     "if let Some(checkpoint) = foreign_checkpoint.as_ref() {"),
    ("            checkpoint.durability()?;", "            let _ = checkpoint.durability();"),
    # A published block's checkpoint publishes once, after the terminal writers.
    ("                checkpoint.publish();\n", ""),
    ("                .is_some_and(|publication| publication.published)", "                .is_some()"),
    ("boundary.persist(&state_ref.kura).map_err(|error| {",
     "boundary.persist(&foreign.kura).map_err(|error| {"),
    ("tip.height() == block_height && tip.iroha_hash() == block_header_hash",
     "tip.height() == block_height"),
    ("if published_tip.is_some() {", "if native_execution_tip.get().is_some() {"),
    ("if published_tip.is_some() {", "if true {"),
    ("learned_history_boundary(&*world, now_ms)",
     "crate::runtime::checkpoint::history_boundary(&*world, now_ms)"),
    (".chain(state_ref.kura.upgrade_checkpoint().copied())", ""),
    ("crate::runtime::keyed_state::selected(world.runtime_selection())", "true"),
    ("history_boundary(world, now_ms)", "history_boundary(world, 0)"),
    ("fn learned_history_boundary(", "#[cfg(test)]\nfn learned_history_boundary("),
    ("release_lower = clock.and_then(|_| visibility_monotonic_ns());",
     "release_lower = clock.and_then(|_| visibility_monotonic_ns());\n"
     "                if release_lower.is_none() { return Ok(()); }"),
))
def test_publication_retains_original_block_capture_policy(
    original: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Publication retries keep the block-captured policy and retained original owner."""
    state = guard.read(STATE_PATH)
    guard.require_parliament_commit_publication(state)
    path = "crates/iroha_core/src/state/publication.rs"
    source = guard.read(path)
    assert source.count(original) == 1
    changed = source.replace(original, replacement, 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read",
                        lambda target: changed if target == path else original_read(target))
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_parliament_commit_publication(state)


ENGINE_LINT = (
    "#[expect(\n    clippy::result_large_err,\n"
    '    reason = "Refusal returns the original retained owner without an additional fallible '
    'error allocation"\n)]\n'
    "impl<'state> StateBlock<'state> {"
)


@pytest.mark.parametrize("replacement,message", (
    ("#[cfg(any())]\n" + ENGINE_LINT, "declaration must retain its unconditional owner"),
    (ENGINE_LINT.replace("impl<'state>", "#[cfg(test)]\nimpl<'state>", 1),
     "original publication changed its reviewed lint attributes"),
    (ENGINE_LINT.replace("allocation", "allocation box", 1),
     "original publication changed its reviewed lint attributes"),
    ("impl<'state> StateBlock<'state> {", "original publication changed its reviewed lint attributes"),
), ids=("disabled", "conditional-impl", "changed-reason", "removed-lint"))
def test_publication_engine_owner_tolerates_only_its_reviewed_lint(
    replacement: str, message: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Only the exact reviewed lint expectation may precede the retained publication engine."""
    state = guard.read(STATE_PATH)
    guard.require_parliament_commit_publication(state)
    publication = guard.read(PUBLICATION_PATH)
    assert publication.count(ENGINE_LINT) == 1
    changed = publication.replace(ENGINE_LINT, replacement, 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda path:
                        changed if path == PUBLICATION_PATH else original_read(path))
    with pytest.raises(RuntimeError, match=re.escape(f"{PUBLICATION_PATH}: {message}")):
        guard.require_parliament_commit_publication(state)


BEACON_SOURCE_PATHS = (
    guard.EPOCH_BEACON_PATH, guard.BEACON_PRODUCER_PATH, guard.BEACON_READINESS_PATH,
)
HC224_HOOK = '#[cfg(all(test, sumeragi_core_mutation = "HC224"))]\n    {'
NATIVE_ONLY = (
    '    #[cfg(not(all(test, sumeragi_core_mutation = "HC224")))]\n    {\n        Ok(native)\n    }'
)
PARLIAMENT_DISJUNCT = (
    "Ok(native\n            || world\n                .parliament_required_beacon_pulse_slots()\n"
    "                .get(&(BeaconSessionId::for_network_v1(&current.network_id), height))\n"
    "                .is_some_and(|attempts| !attempts.is_empty()))"
)
ROOT_SCOPE_TEST = (
    "fn retained_parliament_slot_row_creates_no_demand_on_private_or_global_root() {"
)


def _beacon_sources() -> dict[str, str]:
    return {path: guard.read(path) for path in BEACON_SOURCE_PATHS}


def test_indexed_beacon_requirement_gates_native_admission_and_production() -> None:
    """Native-only demand gates follower admission, activation, readiness and witness building."""
    guard.require_parliament_beacon_requirement(*_beacon_sources().values())
    body = ast.parse(inspect.getsource(guard.main))
    calls = [node.func.id for node in ast.walk(body)
             if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)]
    assert calls.count("require_parliament_beacon_requirement") == 1


@pytest.mark.parametrize("path,old,new", (
    (guard.EPOCH_BEACON_PATH,
     "record.session.adaptive_dkg.session.authority_generation\n"
     "            != current.authorization.authority_generation",
     "false"),
    (guard.EPOCH_BEACON_PATH, "pulse: Some(pulse),", "pulse: None,"),
    (guard.BEACON_PRODUCER_PATH,
     "let parent = state.native_execution_tip().ok_or_else(|| {",
     "let parent = other.native_execution_tip().ok_or_else(|| {"),
    (guard.BEACON_PRODUCER_PATH,
     "if parent.core_hash() != context.parent_hash || parent.result() != context.parent_result",
     "if false"),
    (guard.BEACON_PRODUCER_PATH, "block_hash: parent.iroha_hash(),", "block_hash: other.iroha_hash(),"),
    (guard.BEACON_PRODUCER_PATH,
     "state.block_hashes().last() == Some(&parent.iroha_hash())", "true"),
    (guard.BEACON_PRODUCER_PATH, "parent.height() != applied.0", "false"),
    (guard.BEACON_PRODUCER_PATH, "|| !journal_matches", "|| false"),
    (guard.BEACON_PRODUCER_PATH,
     "let parent = self.parent_source(state, context, applied)?;",
     "let parent = self.parent_source(other, context, applied)?;"),
    (guard.BEACON_PRODUCER_PATH,
     "let parent = self.parent_source(state, context, applied)?;",
     "let parent = self.parent_source(state, context, applied).unwrap();"),
    (guard.EPOCH_BEACON_PATH, "let native = current.mode == ConsensusMode::Npos\n",
     "let native = current.mode != ConsensusMode::Npos\n"),
    (guard.EPOCH_BEACON_PATH, "height.checked_add(1) == Some(current.authorization.last_height)",
     "height.checked_add(2) == Some(current.authorization.last_height)"),
    (guard.EPOCH_BEACON_PATH, "        && (height.checked_add(1)", "        || (height.checked_add(1)"),
    (guard.EPOCH_BEACON_PATH, "pq && height.checked_add(2)", "height.checked_add(2)"),
    (guard.EPOCH_BEACON_PATH, "pq && height.checked_add(2)", "pq && height.checked_add(3)"),
    (guard.EPOCH_BEACON_PATH, "world.global_beacon_key_sessions().iter().next().is_some()", "false"),
    (guard.EPOCH_BEACON_PATH, "        if supplied.is_some() {", "        if false {"),
    (guard.BEACON_PRODUCER_PATH, "if required => Some(PqDuty::PublicFrame)", "=> Some(PqDuty::PublicFrame)"),
    (guard.BEACON_PRODUCER_PATH, "self.pq_duty = pq_duty;", "self.pq_duty = None;"),
    (guard.BEACON_READINESS_PATH, "super::super::required(root_scope, world, current, context.height)",
     "super::super::required(root_scope, world, current, context.height + 1)"),
    # The retired rule: a committed Parliament slot row is consensus demand.
    (guard.EPOCH_BEACON_PATH, NATIVE_ONLY,
     NATIVE_ONLY.replace("Ok(native)", PARLIAMENT_DISJUNCT)),
    (guard.EPOCH_BEACON_PATH, NATIVE_ONLY, NATIVE_ONLY.replace("Ok(native)", "Ok(true)")),
    (guard.EPOCH_BEACON_PATH, NATIVE_ONLY, ""),
    (guard.EPOCH_BEACON_PATH, HC224_HOOK, "#[cfg(test)]\n    {"),
    (guard.EPOCH_BEACON_PATH, HC224_HOOK, "{"),
    (guard.EPOCH_BEACON_PATH, HC224_HOOK, HC224_HOOK.replace("HC224", "HC221")),
    (guard.EPOCH_BEACON_PATH, HC224_HOOK, HC224_HOOK.replace("all(test, ", "any(test, ")),
    (guard.EPOCH_BEACON_PATH, 'sumeragi_core_mutation = "HC224")))]',
     'sumeragi_core_mutation = "HC221")))]'),
    (guard.EPOCH_BEACON_PATH, ".get(&(BeaconSessionId::for_network_v1(&current.network_id), height))",
     ".get(&(BeaconSessionId::for_network_v1(&current.network_id), height + 1))"),
    (guard.EPOCH_BEACON_PATH, "                .is_some_and(|attempts| !attempts.is_empty()))\n    }",
     "                .is_some_and(|attempts| attempts.is_empty()))\n    }"),
    # A second index read anywhere else in the live file.
    (guard.EPOCH_BEACON_PATH, "    let demanded = required(scope, world, current, height)?;",
     "    let demanded = required(scope, world, current, height)?\n"
     "        || world.parliament_required_beacon_pulse_slots().iter().next().is_some();"),
    (guard.EPOCH_BEACON_PATH, "    validate_pending_slot(world, current, height)?;\n",
     "    validate_pending_slot(world, current, height)?;\n"
     "    let _attempts = world.parliament_attempts();\n"),
    (guard.EPOCH_BEACON_PATH,
     "    if world.global_beacon_pulses().get(&pulse.pulse_id).is_some() {\n"
     '        return Err("native beacon witness repeats a committed pulse".into());\n    }\n', ""),
    (guard.EPOCH_BEACON_PATH,
     "world.active_global_beacon_key_session() != Some(pulse.session_id)", "false"),
    (guard.EPOCH_BEACON_PATH, "!record.is_active_at(height)", "false"),
    (guard.EPOCH_BEACON_PATH,
     "record.session.adaptive_dkg.finalized_at_height > parent", "false"),
    # validate_pending_slot keeps uniqueness, count equality and the monotonic cursor.
    (guard.EPOCH_BEACON_PATH, "    if world.global_beacon_pulse_slots().get(&slot).is_some()\n",
     "    if false\n"),
    (guard.EPOCH_BEACON_PATH, "!= world.global_beacon_pulses().len()",
     "> world.global_beacon_pulses().len()"),
    (guard.EPOCH_BEACON_PATH, ") <= (previous.height, previous.round)",
     ") < (previous.height, previous.round)"),
    (guard.EPOCH_BEACON_PATH,
     "    } else if world.global_beacon_pulses().iter().next().is_some() {\n"
     '        return Err("native beacon history lost its latest cursor".into());\n    }',
     "    }"),
    # The retired veto: a Parliament-classified slot closes the consensus slot.
    (guard.EPOCH_BEACON_PATH, "    if world.global_beacon_pulse_slots().get(&slot).is_some()\n",
     "    if world\n        .parliament_required_beacon_pulse_slots()\n        .get(&slot)\n"
     "        .is_some_and(|attempts| !attempts.is_empty())\n"
     "        || world.global_beacon_pulse_slots().get(&slot).is_some()\n"),
    # The readiness horizon is the native boundary pulse or nothing.
    (guard.BEACON_READINESS_PATH, "let next = (current.mode == ConsensusMode::Npos)",
     "let next = (current.mode != ConsensusMode::Npos)"),
    (guard.BEACON_READINESS_PATH, "            .filter(|height| *height >= context.height);",
     "            .filter(|height| *height >= context.height);\n"
     "        let _slots = world.parliament_required_beacon_pulse_slots();"),
    (guard.BEACON_READINESS_PATH, "            .filter(|height| *height >= context.height);",
     "            .filter(|height| *height >= context.height)\n"
     "            .or_else(|| governance_slot_after(world, context.height));"),
    (guard.BEACON_READINESS_PATH, "            next_required_pulse_height: next,",
     "            next_required_pulse_height: None,"),
    (guard.BEACON_READINESS_PATH, "            next_required_pulse_height: next,",
     "            next_required_pulse_height: next.min(governance_height),"),
    (guard.BEACON_READINESS_PATH, "next.is_some_and(|height| record.is_active_at(height));",
     "true;"),
    (guard.BEACON_READINESS_PATH,
     "        if !super::super::owns_global_control(root_scope, world, current)", "        if false"),
    (guard.BEACON_READINESS_PATH, "    pub(crate) fn refresh_readiness(",
     "    fn governance_slots(world: &impl WorldReadOnly) -> usize {\n"
     "        world.parliament_attempts().iter().count()\n    }\n"
     "    pub(crate) fn refresh_readiness("),
    (guard.BEACON_PRODUCER_PATH, "        let active = if required && pq_duty.is_none() {",
     "        let _ = state.world().parliament_required_beacon_pulse_slots();\n"
     "        let active = if required && pq_duty.is_none() {"),
    # The in-file unit test of the retained index row.
    (guard.EPOCH_BEACON_PATH, "assert_eq!(required(scope, &view, &epoch, 7), Ok(false));",
     "assert_eq!(required(scope, &view, &epoch, 7), Ok(true));"),
    (guard.EPOCH_BEACON_PATH,
     "            required(SumeragiRootScope::Global, &view, &epoch, 7),\n            Ok(false)",
     "            required(SumeragiRootScope::Global, &view, &epoch, 7),\n            Ok(true)"),
    (guard.EPOCH_BEACON_PATH, "            .insert(slot, row.clone());", "            .remove(slot);"),
    (guard.EPOCH_BEACON_PATH, '.contains("global epoch or beacon")', '.contains("Parliament")'),
    (guard.EPOCH_BEACON_PATH, "    #[test]\n    " + ROOT_SCOPE_TEST, "    " + ROOT_SCOPE_TEST),
    (guard.EPOCH_BEACON_PATH, "    #[test]\n    " + ROOT_SCOPE_TEST,
     "    #[test]\n    #[ignore]\n    " + ROOT_SCOPE_TEST),
    (guard.EPOCH_BEACON_PATH, "#[cfg(test)]\nmod root_scope_tests {",
     "#[cfg(any())]\nmod root_scope_tests {"),
    (guard.EPOCH_BEACON_PATH, "let demanded = required(scope, world, current, height)?;",
     "let demanded = false;"),
    (guard.EPOCH_BEACON_PATH, "        return if demanded {", "        return if false {"),
    (guard.EPOCH_BEACON_PATH,
     '    if !demanded {\n        return Err("native beacon control witness was not requested".into());\n    }\n',
     ""),
    (guard.EPOCH_BEACON_PATH, "    validate_pending_slot(world, current, height)?;\n", ""),
    (guard.EPOCH_BEACON_PATH,
     "authenticated_global_threshold_beacon_roster_hash_iter_v1(&record.session, peers)",
     "authenticated_global_threshold_beacon_roster_hash_iter_v1(&record.session, foreign_peers)"),
    (guard.BEACON_PRODUCER_PATH,
     "let active = if required && pq_duty.is_none() {",
     "let active = if true {"),
    (guard.BEACON_PRODUCER_PATH,
     "            super::validate_pending_slot(state.world(), current, context.height)\n"
     "                .map_err(NativeBeaconError::Source)?;\n", ""),
    (guard.BEACON_PRODUCER_PATH,
     "        if self.prepared.as_ref() == Some(context) {\n            return Ok(current);\n        }\n", ""),
    (guard.BEACON_PRODUCER_PATH, "        self.active = active;\n", "        self.active = None;\n"),
    (guard.BEACON_PRODUCER_PATH,
     "            Some(active) => Some(active.finalized.ok_or(NativeBeaconError::AwaitingShares {\n"
     "                height: context.height,\n            })?),",
     "            Some(active) => active.finalized,"),
    (guard.BEACON_PRODUCER_PATH,
     "        if self.prepared.as_ref() != Some(&source) {\n"
     "            return Err(NativeBeaconError::Context);\n        }\n", ""),
    (guard.BEACON_PRODUCER_PATH, "        let active = if required && pq_duty.is_none() {",
     "        let _ = attempt.requires_beacon_pulse_at(slot);\n        let active = if required && pq_duty.is_none() {"),
    (guard.BEACON_PRODUCER_PATH,
     "            signer\n"
     "                .attest_partial_signing_capability(active.aggregator.session(), index)\n"
     "                .map_err(|_| NativeBeaconError::LocalSigning)?;\n", ""),
    (guard.BEACON_PRODUCER_PATH,
     "            signer\n"
     "                .attest_partial_signing_capability(active.aggregator.session(), index)\n"
     "                .map_err(|_| NativeBeaconError::LocalSigning)?;",
     "            signer\n"
     "                .attest_partial_signing_capability(active.aggregator.session(), index)\n"
     "                .unwrap();"),
    (guard.BEACON_PRODUCER_PATH,
     "        if active.own.is_none()\n            && let", "        if active.own.is_some()\n            && let"),
))
def test_beacon_requirement_rejects_lost_demand_or_unauthenticated_activation(
    path: str, old: str, new: str,
) -> None:
    """Demand, admission refusals, activation and missing-pulse refusal cannot be bypassed."""
    sources = _beacon_sources()
    guard.require_parliament_beacon_requirement(*sources.values())
    assert sources[path].count(old) == 1
    sources[path] = sources[path].replace(old, new, 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_parliament_beacon_requirement(*sources.values())


@pytest.mark.parametrize("path,old,new", (
    (guard.EPOCH_BEACON_PATH, "scope.validate().map_err(|error| error.to_string())?;", ""),
    (guard.EPOCH_BEACON_PATH, "if matches!(scope, SumeragiRootScope::Global)", "if true"),
    (guard.EPOCH_BEACON_PATH, "current.mode != ConsensusMode::Permissioned", "false"),
    (guard.EPOCH_BEACON_PATH,
     "        || current.authorization.beacon != BeaconEpochBindingV1::Bootstrap", "        || false"),
    # The retired rule: a Parliament row refuses or grants private-root custody.
    (guard.EPOCH_BEACON_PATH, "        || world.active_global_beacon_key_session().is_some()\n",
     "        || world.parliament_required_beacon_pulse_slots().iter().next().is_some()\n"
     "        || world.active_global_beacon_key_session().is_some()\n"),
    (guard.EPOCH_BEACON_PATH, '"private root cannot own global epoch or beacon control"',
     '"private root cannot own global epoch, Parliament, or beacon control"'),
    (guard.EPOCH_BEACON_PATH, "|| world.active_global_beacon_key_session().is_some()", "|| false"),
    (guard.EPOCH_BEACON_PATH, "        || world.global_beacon_pulses().iter().next().is_some()\n", "        || false\n"),
    (guard.EPOCH_BEACON_PATH, "if !owns_global_control(scope, world, current)?", "if false"),
    (guard.EPOCH_BEACON_PATH, "(1, None) if supplied.is_none() => {}", "(1, None) => {}"),
    (guard.EPOCH_BEACON_PATH, "context.validate().map_err(str::to_owned)?;", ""),
    (guard.EPOCH_BEACON_PATH, "context.epoch != current.authorization.epoch", "false"),
    (guard.EPOCH_BEACON_PATH, "context.epoch_context_id != current.context_id()?", "false"),
    (guard.EPOCH_BEACON_PATH, "height < current.authorization.first_height", "false"),
    (guard.EPOCH_BEACON_PATH, "height > current.authorization.last_height", "false"),
    (guard.EPOCH_BEACON_PATH, "u64::try_from(hashes.hash_count())", "u64::try_from(other.hash_count())"),
    (guard.EPOCH_BEACON_PATH, "pulse.network_id != current.network_id", "false"),
    (guard.EPOCH_BEACON_PATH, "pulse.height != height", "false"),
    (guard.EPOCH_BEACON_PATH,
     "pulse.round != crate::beacon::GLOBAL_THRESHOLD_BEACON_PULSE_ROUND_V1", "false"),
    (guard.EPOCH_BEACON_PATH, ".hash_at(index)", ".hash_at(0)"),
    (guard.BEACON_PRODUCER_PATH,
     "crate::sumeragi::lanes::routing::committed_root_scope(state.world())",
     "Some(SumeragiRootScope::Global)"),
    (guard.BEACON_PRODUCER_PATH,
     "let required = super::required(root_scope, state.world(), current, context.height)",
     "let required = super::required(SumeragiRootScope::Global, state.world(), current, context.height)"),
    (guard.BEACON_PRODUCER_PATH,
     "                NativeBeaconError::Source(\"native control requires immutable root scope\".into())",
     "                NativeBeaconError::Context"),
))
def test_beacon_requirement_preserves_authenticated_root_scope_and_parent_cut(
    path: str, old: str, new: str,
) -> None:
    """Private control custody, native context and exact parent source cannot be substituted."""
    sources = _beacon_sources()
    guard.require_parliament_beacon_requirement(*sources.values())
    assert sources[path].count(old) == 1
    sources[path] = sources[path].replace(old, new, 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_parliament_beacon_requirement(*sources.values())


@pytest.mark.parametrize("path,anchor,replacement", (
    (guard.EPOCH_BEACON_PATH, "        Ok(native)\n",
     "        // Not here: world.parliament_required_beacon_pulse_slots() is hook-only.\n"
     "        Ok( native )\n"),
    (guard.EPOCH_BEACON_PATH, "    let demanded = required(scope, world, current, height)?;",
     "    /* Parliament attempt rows are never scanned */\n"
     "    let demanded =\n        required( scope, world, current, height )?;"),
    (guard.EPOCH_BEACON_PATH, "    let slot = (BeaconSessionId::for_network_v1(&current.network_id), height);\n"
     "    if world.global_beacon_pulse_slots()",
     "    let slot = (\n        BeaconSessionId::for_network_v1(&current.network_id),\n        height\n    );\n"
     "    // No governance veto.\n    if world.global_beacon_pulse_slots()"),
    (guard.BEACON_READINESS_PATH, "            next_required_pulse_height: next,",
     "            // Governance slots (Parliament sortition, timed-OVN release) never enter.\n"
     "            next_required_pulse_height:\n                next,"),
    (guard.BEACON_READINESS_PATH, "    pub(crate) fn refresh_readiness(",
     "    const GOVERNANCE_NOTE: &'static str = \"Parliament slots create no demand\";\n"
     "    pub(crate) fn refresh_readiness("),
    (guard.BEACON_PRODUCER_PATH, "        let active = if required && pq_duty.is_none() {",
     "        // Parliament state is not consulted.\n        let active = if required && pq_duty.is_none() {"),
))
def test_beacon_requirement_accepts_comment_literal_and_layout_changes(
    path: str, anchor: str, replacement: str,
) -> None:
    """Comments, literals and whitespace neither read governance state nor lose a pin."""
    sources = _beacon_sources()
    assert sources[path].count(anchor) == 1
    sources[path] = sources[path].replace(anchor, replacement, 1)
    guard.require_parliament_beacon_requirement(*sources.values())


def test_beacon_requirement_checks_root_before_reusing_prepared_context() -> None:
    """A cached reducer cannot bypass immutable scope selection or its error propagation."""
    sources = _beacon_sources()
    producer = sources[guard.BEACON_PRODUCER_PATH]
    guard.require_parliament_beacon_requirement(*sources.values())
    early_return = "        if self.prepared.as_ref() == Some(context) {\n            return Ok(current);\n        }\n"
    scope_start = "        let root_scope = crate::sumeragi::lanes::routing::committed_root_scope(state.world())"
    assert producer.count(early_return) == producer.count(scope_start) == 1
    moved = producer.replace(early_return, "").replace(scope_start, early_return + scope_start)
    sources[guard.BEACON_PRODUCER_PATH] = moved
    with pytest.raises(RuntimeError, match=re.escape(guard.BEACON_PRODUCER_PATH)):
        guard.require_parliament_beacon_requirement(*sources.values())


def test_beacon_requirement_checks_original_parent_before_committed_demand() -> None:
    """Neither schedule selection nor a cached round may precede current tip authentication."""
    sources = _beacon_sources()
    producer = sources[guard.BEACON_PRODUCER_PATH]
    guard.require_parliament_beacon_requirement(*sources.values())
    admission = "        let parent = self.parent_source(state, context, applied)?;\n"
    cached = "        if self.prepared.as_ref() == Some(context) {"
    assert producer.count(admission) == producer.count(cached) == 1
    moved = producer.replace(admission, "").replace(cached, admission + cached, 1)
    sources[guard.BEACON_PRODUCER_PATH] = moved
    assert moved != producer
    with pytest.raises(RuntimeError, match=re.escape(guard.BEACON_PRODUCER_PATH)):
        guard.require_parliament_beacon_requirement(*sources.values())


BLOCK_PATH = "crates/iroha_core/src/block.rs"
PULSE_APPLICATION_PATHS = (BLOCK_PATH, guard.NATIVE_HEADER_SOURCE_PATH, guard.SCHEDULE_EXECUTION_PATH)


def _pulse_application_sources() -> dict[str, str]:
    return {path: guard.read(path) for path in PULSE_APPLICATION_PATHS}


def test_native_beacon_pulse_application_baseline_and_entrypoint() -> None:
    """The header witness is the sole pulse owner and is applied once after admission."""
    guard.require_native_beacon_pulse_application(*_pulse_application_sources().values())
    body = ast.parse(inspect.getsource(guard.main))
    calls = [node.func.id for node in ast.walk(body)
             if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)]
    assert calls.count("require_native_beacon_pulse_application") == 1


@pytest.mark.parametrize("path,old,new", (
    (guard.SCHEDULE_EXECUTION_PATH, "source.header() != self._curr_block", "false"),
    (guard.SCHEDULE_EXECUTION_PATH,
     "authenticate_successor_context(self, &self._curr_block, expected)?;", ""),
    (guard.SCHEDULE_EXECUTION_PATH, "original.recheck(self, &self._curr_block, expected)?;", ""),
    (guard.SCHEDULE_EXECUTION_PATH, "original.recheck(self, &self._curr_block, expected)?;",
     "original.recheck(self, &foreign_header, expected)?;"),
    (guard.SCHEDULE_EXECUTION_PATH, ".insert(value.pulse_id, value);", ".insert(value.pulse_id, other);"),
    (guard.SCHEDULE_EXECUTION_PATH, "                value.height,", "                value.height + 1,"),
    (guard.SCHEDULE_EXECUTION_PATH, ".insert(slot, value.pulse_id);", ".insert(slot, other.pulse_id);"),
    (guard.SCHEDULE_EXECUTION_PATH,
     "self.sumeragi_schedule = ScheduleStep::Requested {\n            captured,\n            pulse,\n"
     "            root_scope,\n        };\n        Ok(())", "Ok(())"),
    (BLOCK_PATH,
     "            if block.global_beacon_pulse().is_some()\n"
     "                || block.header().global_beacon_pulse_hash().is_some()\n",
     "            if block.header().global_beacon_pulse_hash().is_some()\n"),
    (BLOCK_PATH,
     "            Self::validate_sumeragi_consensus_effects(block)?;\n"
     "            state\n                .block_with_recorded_pristine_carrier_stage(",
     "            state\n                .block_with_recorded_pristine_carrier_stage("),
    (BLOCK_PATH, "                                    profile.sumeragi_pulse(),\n",
     "                                    None,\n"),
    (BLOCK_PATH, "                                    successor_context,\n                                )",
     "                                    None,\n                                )"),
    (BLOCK_PATH, "                                    crate::sumeragi::startup::GENESIS_HEIGHT,\n",
     "                                    2,\n"),
    (BLOCK_PATH, '    include!("block/native_header_source.rs");',
     '    // include!("block/native_header_source.rs");'),
    (guard.NATIVE_HEADER_SOURCE_PATH, "            native_header,\n            native_payload,",
     "            foreign_header,\n            native_payload,"),
    (guard.NATIVE_HEADER_SOURCE_PATH, "successor_context.pq_beacon = None;", ""),
    (guard.NATIVE_HEADER_SOURCE_PATH,
     "                    native_header,\n                    evidence,",
     "                    foreign_header,\n                    evidence,"),
    (guard.NATIVE_HEADER_SOURCE_PATH, "if evidence.is_some() {", "if false {"),
    (guard.NATIVE_HEADER_SOURCE_PATH, "return Ok((None, draw));", "return Ok((pulse, draw));"),
    (guard.SCHEDULE_EXECUTION_PATH, "if pq != lease.is_some()", "if false"),
    (guard.SCHEDULE_EXECUTION_PATH, "!lease.matches(height, expected_context)", "false"),
    (guard.SCHEDULE_EXECUTION_PATH, "selected.current() != current", "false"),
    (guard.NATIVE_HEADER_SOURCE_PATH,
     "crate::sumeragi::epoch_beacon::control::decode(&native_header.control_witness)",
     "crate::sumeragi::epoch_beacon::control::decode(&ControlWitness::empty())"),
    (guard.SCHEDULE_EXECUTION_PATH,
     "                &epoch,\n                height,\n                supplied_pulse,",
     "                &epoch,\n                height,\n                None,"),
    (guard.SCHEDULE_EXECUTION_PATH,
     "                current,\n                height,\n                supplied_pulse,",
     "                current,\n                height,\n                None,"),
    (guard.SCHEDULE_EXECUTION_PATH, "let current = &schedule.ready(height)?.epoch;",
     "let current = &schedule.ready(height + 1)?.epoch;"),
    (guard.SCHEDULE_EXECUTION_PATH,
     "if let (Some(value), Some(link)) = (pulse.pulse(), pulse.link()) {",
     "if let (Some(value), Some(link)) = (supplied_pulse, pulse.link()) {"),
    (guard.SCHEDULE_EXECUTION_PATH,
     "                .insert(GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY, link);\n", ";\n"),
))
def test_native_beacon_pulse_application_rejects_second_owner_or_unverified_write(
    path: str, old: str, new: str,
) -> None:
    """No payload pulse, skipped admission, foreign epoch or unverified write is accepted."""
    sources = _pulse_application_sources()
    owner = (
        guard.rust_item(
            sources[path], "    pub(crate) fn request_sumeragi_schedule_with_preparation(", path,
        )
        if path == guard.SCHEDULE_EXECUTION_PATH else sources[path]
    )
    assert owner.count(old) == 1
    sources[path] = sources[path].replace(owner, owner.replace(old, new, 1), 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_native_beacon_pulse_application(*sources.values())


STORAGE_PATH = "crates/mv/src/storage.rs"


def _storage_iterator_implementation(source: str, owner: str) -> tuple[int, int]:
    """Select the concrete owner, so another implementation cannot be a decoy."""
    marker = f"StorageReadOnly<K, V> for {owner}<'_, K, V, M>"
    assert source.count(marker) == 1
    start = source.rfind("impl<", 0, source.index(marker))
    opening = source.index("{", source.index(marker))
    depth = 1
    for end in range(opening + 1, len(source)):
        depth += (source[end] == "{") - (source[end] == "}")
        if depth == 0:
            return start, end + 1
    raise AssertionError("missing concrete implementation end")


def test_borrowed_storage_iterators_accept_current_complete_owner_families() -> None:
    """All three owners retain lifetime, mode charge, reverse order and exact length."""
    guard.require_storage_borrowed_iterators(guard.read(STORAGE_PATH))


@pytest.mark.parametrize("mutation", (
    "iter_forward_only", "iter_inexact", "range_forward_only",
    "range_owner_lifetime", "iter_static_items", "range_sized_query",
))
def test_borrowed_storage_iterator_trait_rejects_weakened_contract(mutation: str) -> None:
    source = guard.read(STORAGE_PATH)
    start = source.index("pub trait StorageReadOnly")
    end = source.index("mod view {", start)
    trait = source[start:end]
    if mutation == "range_sized_query":
        range_start = trait.index("fn range<Q>")
        changed = trait[:range_start] + trait[range_start:].replace(
            "Q: Ord + ?Sized;", "Q: Ord + Sized;", 1
        )
    else:
        family = "RangeIter" if mutation.startswith("range_") else "Iter"
        match = re.search(rf"type {family}<'a>.*?;", trait, re.S)
        assert match
        declaration = match.group()
        if mutation.endswith("forward_only"):
            replacement = declaration.replace("DoubleEndedIterator", "Iterator")
        elif mutation == "iter_inexact":
            replacement = declaration.replace(" + ExactSizeIterator", "")
        elif mutation == "range_owner_lifetime":
            replacement = re.sub(r"\s+where\s+Self: 'a", "", declaration)
        else:
            replacement = declaration.replace("&'a", "&'static")
        changed = trait[:match.start()] + replacement + trait[match.end():]
    assert changed != trait
    mutated = source[:start] + changed + source[end:] + "\n/* " + trait + " */\n"
    with pytest.raises(RuntimeError, match="borrowed iterator trait contract changed"):
        guard.require_storage_borrowed_iterators(mutated)


@pytest.mark.parametrize("owner", ("View", "Block", "Transaction"))
@pytest.mark.parametrize("family", ("Iter", "RangeIter"))
@pytest.mark.parametrize("mutation", ("erase_charge", "remove_owner_lifetime", "boxed_delegate"))
def test_borrowed_storage_iterators_reject_family_and_allocation_escape(
    owner: str, family: str, mutation: str,
) -> None:
    source = guard.read(STORAGE_PATH)
    start, end = _storage_iterator_implementation(source, owner)
    implementation = source[start:end]
    if mutation == "boxed_delegate":
        receiver = {"View": "txn", "Block": "self.writers.as_ref().blocks", "Transaction": "self.current()"}[owner]
        call = f"{receiver}.iter()" if family == "Iter" else f"{receiver}.range(bounds)"
        assert implementation.count(call) == 1
        changed = implementation.replace(call, f"Box::new({call})", 1)
        message = f"{owner} borrowed iterator must use its original native owner"
    else:
        match = re.search(rf"type {family}<'a>.*?;", implementation, re.S)
        assert match
        declaration = match.group()
        replacement = (declaration.replace("M::Charge", "Untracked")
                       if mutation == "erase_charge"
                       else re.sub(r"\s+where\s+Self: 'a", "", declaration))
        changed = implementation[:match.start()] + replacement + implementation[match.end():]
        message = f"{owner} borrowed iterator family changed"
    assert changed != implementation
    mutated = source[:start] + changed + source[end:] + "\n/* " + implementation + " */\n"
    with pytest.raises(RuntimeError, match=re.escape(message)):
        guard.require_storage_borrowed_iterators(mutated)


@pytest.mark.parametrize("owner", ("View", "Block", "Transaction"))
def test_borrowed_storage_iterators_reject_other_generation_or_order(owner: str) -> None:
    source = guard.read(STORAGE_PATH)
    start, end = _storage_iterator_implementation(source, owner)
    implementation = source[start:end]
    call = {"View": "snapshot.range(bounds)", "Block": "self.writers.as_ref().blocks.range(bounds)",
            "Transaction": "self.current().range(bounds)"}[owner]
    assert implementation.count(call) == 1
    changed = implementation.replace(call, f"{call}.rev()", 1)
    with pytest.raises(RuntimeError, match=f"{owner} borrowed iterator must use its original native owner"):
        guard.require_storage_borrowed_iterators(source[:start] + changed + source[end:])


def test_borrowed_storage_iterator_gate_is_connected_to_main() -> None:
    calls = [node.func.id for node in ast.walk(ast.parse(inspect.getsource(guard.main)))
             if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)]
    assert calls.count("require_storage_borrowed_iterators") == 1


@pytest.mark.parametrize("old,new", (
    ("iroha_data_model::sumeragi_finality::signed_genesis_consensus_metadata(source)",
     "iroha_data_model::sumeragi_finality::signed_genesis_consensus_metadata(other)"),
    # The genesis epoch read below maps its refusal identically; the trailing
    # context binds this mutation to the signed root-scope read alone.
    ("crate::execution_attempt::genesis_read_attempt_error(error, |error| {\n"
     "                        ScheduleError::Epoch(error.to_string())\n"
     "                    })\n"
     "                })?\n"
     "                .sumeragi_context",
     "ScheduleError::Epoch(error.to_string()).into()\n"
     "                })?\n"
     "                .sumeragi_context"),
    ("crate::sumeragi::lanes::routing::committed_root_scope(&self.world)",
     "Some(SumeragiRootScope::Global)"),
    ("                ScheduleError::Epoch(\"native control requires immutable root scope\".into())",
     "                ScheduleError::Malformed"),
    ("                root_scope,\n                &self.world,",
     "                SumeragiRootScope::Global,\n                &self.world,"),
))
def test_native_beacon_application_requires_signed_or_committed_original_root(
    old: str, new: str,
) -> None:
    """Genesis and successors supply authenticated root ownership to both capture branches."""
    sources = _pulse_application_sources()
    guard.require_native_beacon_pulse_application(*sources.values())
    expected_count = 2 if old.startswith("                root_scope,") else 1
    assert sources[guard.SCHEDULE_EXECUTION_PATH].count(old) == expected_count
    sources[guard.SCHEDULE_EXECUTION_PATH] = sources[guard.SCHEDULE_EXECUTION_PATH].replace(old, new)
    with pytest.raises(RuntimeError, match=re.escape(guard.SCHEDULE_EXECUTION_PATH)):
        guard.require_native_beacon_pulse_application(*sources.values())


@pytest.mark.parametrize("path,declaration,original,replacement", (('crates/iroha_core/src/deferred_authority.rs', "fn reject_opaque_committee_operations_with<'a, F>(", 'depth > MAX_OPAQUE_DEFERRED_PROPOSAL_DEPTH', 'false'), ('crates/iroha_core/src/deferred_authority.rs', "fn reject_opaque_committee_operations_with<'a, F>(", 'reject_opaque_committee_operation(instruction, index)?;', 'let _ = instruction;'), ('crates/iroha_core/src/deferred_authority.rs', "fn reject_opaque_committee_operations_with<'a, F>(", 'resolve(&approval)', 'None'), ('crates/iroha_core/src/deferred_authority.rs', "fn reject_opaque_committee_operations_with<'a, F>(", 'if visited.insert(identity)', 'if false'), ('crates/iroha_core/src/deferred_authority.rs', "fn reject_opaque_committee_operations_with<'a, F>(", 'proposal.instructions.iter(),', '&[], '), ('crates/iroha_core/src/deferred_authority.rs', "fn reject_opaque_committee_operations_with<'a, F>(", 'proved.overlay.iter(),', '&[], '), ('crates/iroha_core/src/deferred_authority.rs', "fn reject_opaque_committee_operations_with<'a, F>(", 'std::slice::from_ref(instruction),', '&[], '), ('crates/iroha_core/src/validation_fee.rs', 'pub(crate) fn enforce_validation_fee_admission(', 'active_policy(state_transaction)?', 'None::<()>'), ('crates/iroha_core/src/validation_fee.rs', 'pub(crate) fn enforce_validation_fee_admission(', 'crate::retail_fee::admit(tx, state_transaction)?;', 'let _ = tx;'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn admit(', 'RETAIL_FEE_ASSESSMENT_METADATA_KEY', 'UNAUTHENTICATED_ASSESSMENT_KEY'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn admit(', 'Some(*tx.hash().as_ref())', 'Some([0; 32])'), ('crates/iroha_core/src/retail_fee.rs', 'fn bind_assessment(', 'now >= assessment.expires_at_ms', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'fn bind_assessment(', 'if stx.world.retail_fee_assessment.is_some()', 'if false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn admit_deferred(', '&& reviewed.replace(assessment).is_some()', '&& false'), ('crates/iroha_core/src/retail_fee.rs', 'fn decode_assessment_marker(', 'log.msg.len() > 4096', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'fn decode_assessment_marker(', 'norito::decode_canonical(&bytes)', 'norito::decode_from_bytes(&bytes)'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn execute_assessment_marker(', 'stx.multisig_deferred_execution_stack.is_empty()', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn execute_assessment_marker(', '!stx.world.retail_fee_assessment_marker_pending', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn execute_assessment_marker(', 'stx.world.retail_fee_assessment.as_ref() != Some(&assessment)', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn execute_assessment_marker(', 'stx.world.retail_fee_assessment_marker_pending = false;', 'stx.world.retail_fee_assessment_marker_pending = true;'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn record_payment(', 'if stx.world.retail_fee_assessment.is_none()', 'if false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn record_payment(', 'approved_amount == amount', 'true'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'if stx.world.retail_fee_assessment_marker_pending', 'if false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'if !stx.world.retail_fee_exempt_payments.is_empty()', 'if false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'observed.iter().any(|(id, _)| id != source)', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'from.checked_sub(assessment.fee_minor)', 'Some(from)'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'source_transaction_hash: Some(source_transaction_hash)', 'source_transaction_hash: Some([0; 32])'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'assessment: Some(assessment.clone())', 'assessment: None'), ('crates/iroha_core/src/tx.rs', 'pub(crate) fn validate_stateful_admission(', 'crate::validation_fee::enforce_validation_fee_admission(tx, state_transaction)', 'Ok::<(), ExecutionAttemptError<TransactionRejectionReason>>(())'), ('crates/iroha_core/src/tx.rs', 'fn execute_signed_transaction_in_overlay(', 'crate::retail_fee::finalize(state_transaction)?;', 'let _ = state_transaction;'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'assessment.retail_enrolled != expected.retail_enrolled', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'assessment.account_id != expected.account_id', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'assessment.billing_month_start_ms != expected.billing_month_start_ms', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'assessment.policy_revision != expected.policy_revision', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'assessment.payments_used_before != expected.payments_used_before', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'assessment.qualifying_payments != expected.qualifying_payments', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'assessment.fee_minor != expected.fee_minor', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'assessment.state_commitment != expected.state_commitment', 'false'), ('crates/iroha_core/src/retail_fee.rs', 'pub(crate) fn finalize(', 'assessment.intent_hash != expected.intent_hash', 'false')))
def test_native_fee_boundary_rejects_changed_live_authority_or_assessment(
    path: str, declaration: str, original: str, replacement: str,
) -> None:
    """An intact spelling in a detached comment cannot replace the actual owner."""
    sources = _fee_boundary_sources()
    _check_fee_boundary(sources)
    body = guard.rust_item(sources[path], declaration, path)
    # Typed and opaque proposals each need their own live traversal.
    sites = list(re.finditer(re.escape(original), body))
    assert len(sites) == (2 if original == "proposal.instructions.iter()," else 1)
    for site in sites:
        mutated = body[:site.start()] + replacement + body[site.end():]
        changed = sources[path].replace(body, mutated, 1) + "\n/* " + original + " */\n"
        with pytest.raises(RuntimeError):
            _check_fee_boundary({**sources, path: changed})


@pytest.mark.parametrize("method", ("fn apply_in_place(", "fn apply_after_batch_preflight("))
def test_native_fee_boundary_requires_each_common_asset_payment_hook(method: str) -> None:
    sources = _fee_boundary_sources()
    path = FEE_BOUNDARY_PATHS[3]
    outer = guard.rust_item(sources[path], "impl PreparedNumericTransferPlan {", path)
    body = guard.rust_item(outer, method, path)
    original = "crate::retail_fee::record_payment("
    assert body.count(original) == 1
    changed = outer.replace(body, body.replace(original, "crate::retail_fee::ignore_payment(", 1), 1)
    sources[path] = sources[path].replace(outer, changed, 1) + "\n/* " + original + " */\n"
    with pytest.raises(RuntimeError):
        _check_fee_boundary(sources)


@pytest.fixture(scope="module")
def prepared_transfer_plan() -> str:
    path = FEE_BOUNDARY_PATHS[3]
    plan = guard.rust_item(guard.read(path), "impl PreparedNumericTransferPlan {", path)
    guard.require_transfer_payment_order(plan, path)
    return plan


@pytest.mark.parametrize("replacement", (
    "let _ = self.apply_in_place(state_transaction);",
    "if false { self.apply_in_place(state_transaction)?; }",
    "self.apply_in_place(state_transaction)?; self.apply_in_place(state_transaction)?;",
))
def test_native_fee_boundary_requires_checked_transfer_delegation(
    prepared_transfer_plan: str, replacement: str,
) -> None:
    """A successful wrapper always consumes the result of exactly one application."""
    original = "self.apply_in_place(state_transaction)?;"
    assert prepared_transfer_plan.count(original) == 1
    changed = prepared_transfer_plan.replace(original, replacement + " /* " + original + " */")
    with pytest.raises(RuntimeError, match="propagate in-place apply"):
        guard.require_transfer_payment_order(changed, FEE_BOUNDARY_PATHS[3])


@pytest.mark.parametrize("method", ("fn apply_in_place(", "fn apply_after_batch_preflight("))
@pytest.mark.parametrize("mutation", ("late", "bypass", "ignore", "double", "wrong_delta"))
def test_native_fee_boundary_requires_one_checked_payment_before_each_write(
    prepared_transfer_plan: str, method: str, mutation: str,
) -> None:
    """The live assessment and the exact transfer must remain in the same checked path."""
    path = FEE_BOUNDARY_PATHS[3]
    body = guard.rust_item(prepared_transfer_plan, method, path)
    start = body.index("if self.retail_payment {")
    middle = body.index("state_transaction", body.index(")?;", start))
    end = body.index(")?;", middle) + 3
    payment, write = body[start:middle], body[middle:end]
    changed = {
        "late": write + payment,
        "bypass": "if false {" + payment + "}" + write,
        "ignore": payment.replace(")?;", ").ok();") + write,
        "double": payment + write + payment,
        "wrong_delta": payment + write.replace("&self.amount,", "&other.amount,"),
    }[mutation]
    assert changed != body[start:end]
    mutated = body[:start] + changed + body[end:]
    with pytest.raises(RuntimeError, match="native assessment must precede"):
        guard.require_transfer_payment_order(prepared_transfer_plan.replace(body, mutated, 1), path)


CORE_MODULE_LINT = "#[cfg_attr(test, deny(clippy::large_stack_arrays))]\n"


@pytest.mark.parametrize("attributes", (
    CORE_MODULE_LINT + "#[cfg(any())]\n", "#[cfg(any())]\n" + CORE_MODULE_LINT,
    "#[cfg_attr(test, cfg(any()))]\n", "#[cfg(not(test))]\n", '#[path = "decoy.rs"]\n',
))
@pytest.mark.parametrize("module", ("deferred_authority", "retail_fee", "validation_fee", "tx"))
def test_native_fee_boundary_requires_unconditional_registered_owners(module: str, attributes: str) -> None:
    """Only the reviewed test-only lint level may precede a native fee owner module."""
    sources = _fee_boundary_sources()
    _check_fee_boundary(sources)
    path = FEE_BOUNDARY_PATHS[5]
    prefix = "pub(crate)" if module == "deferred_authority" else "pub"
    declaration = prefix + " mod " + module + ";"
    assert sources[path].count(CORE_MODULE_LINT + declaration) == 1
    sources[path] = sources[path].replace(CORE_MODULE_LINT + declaration, attributes + declaration, 1)
    with pytest.raises(RuntimeError, match="must be unconditional"):
        _check_fee_boundary(sources)


@pytest.mark.parametrize("path,declaration", (
    (FEE_BOUNDARY_PATHS[4], "mod authority_admission;"),
    (FEE_BOUNDARY_PATHS[4], "pub(crate) use authority_admission::{"),
    (FEE_BOUNDARY_PATHS[6], "pub(crate) fn multisig_instruction_attempt("),
))
def test_native_fee_boundary_requires_live_multisig_observer(path: str, declaration: str) -> None:
    """A test-only decoder or re-export cannot protect the live recursive scan."""
    sources = _fee_boundary_sources()
    _check_fee_boundary(sources)
    assert sources[path].count(declaration) == 1
    sources[path] = sources[path].replace(declaration, "#[cfg(test)]\n" + declaration, 1)
    with pytest.raises(RuntimeError, match="must be unconditional"):
        _check_fee_boundary(sources)


def test_native_fee_boundary_requires_the_decoding_helper_to_be_exported() -> None:
    """The transaction module must expose the observed decoder used at the call site."""
    sources = _fee_boundary_sources()
    _check_fee_boundary(sources)
    path = FEE_BOUNDARY_PATHS[4]
    export = guard.rust_item(sources[path], "pub(crate) use authority_admission::{", path)
    assert export.count("multisig_instruction_attempt,") == 1
    sources[path] = sources[path].replace(export, export.replace("multisig_instruction_attempt,", ""))
    with pytest.raises(RuntimeError, match=re.escape(path)):
        _check_fee_boundary(sources)


@pytest.mark.parametrize("mutation", ("missing", "duplicate", "before_runtime", "after_sequence"))
def test_native_fee_boundary_finalizes_once_after_runtime_and_triggers_before_sequence(mutation: str) -> None:
    sources = _fee_boundary_sources()
    _check_fee_boundary(sources)
    path = FEE_BOUNDARY_PATHS[4]
    body = guard.rust_item(sources[path], "fn execute_signed_transaction_in_overlay(", path)
    call = "crate::retail_fee::finalize(state_transaction)?;"
    assert body.count(call) == 1
    if mutation == "missing":
        changed = body.replace(call, "", 1)
    elif mutation == "duplicate":
        changed = body.replace(call, call + call, 1)
    elif mutation == "before_runtime":
        runtime = "Self::validate_transaction_with_runtime_executor(signed, state_transaction, ivm_cache)?;"
        assert body.count(runtime) == 1
        changed = body.replace(call, "", 1).replace(runtime, call + runtime, 1)
    else:
        sequence = ".insert(authority.clone(), seq);"
        assert body.count(sequence) == 1
        changed = body.replace(call, "", 1).replace(sequence, sequence + call, 1)
    sources[path] = sources[path].replace(body, changed, 1) + "\n/* " + call + " */\n"
    with pytest.raises(RuntimeError):
        _check_fee_boundary(sources)


@pytest.mark.parametrize("original,replacement", (
    ("        Self::execute_signed_transaction_in_overlay(\n            signed,",
     "        crate::retail_fee::finalize(state_transaction)?;\n"
     "        Self::execute_signed_transaction_in_overlay(\n            signed,"),
    ("Self::execute_signed_transaction_in_overlay(\n            signed,\n",
     "Self::execute_unmetered_signed_transaction(\n            signed,\n"),
    ("            TransactionEntrypoint::External(signed) => signed,",
     "            TransactionEntrypoint::External(_) => foreign_signed,"),
    ("            genesis,\n            true,\n        )", "            genesis,\n            false,\n        )"),
))
def test_native_fee_boundary_accepted_entrypoint_delegates_to_the_signed_owner(
    original: str, replacement: str,
) -> None:
    """The accepted owner hands its external input to the one fee-finishing signed owner."""
    sources = _fee_boundary_sources()
    _check_fee_boundary(sources)
    path = FEE_BOUNDARY_PATHS[4]
    body = guard.rust_item(sources[path], "pub(crate) fn execute_accepted_transaction_in_overlay(", path)
    assert body.count(original) == 1
    sources[path] = sources[path].replace(body, body.replace(original, replacement, 1), 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        _check_fee_boundary(sources)


@pytest.mark.parametrize("original,replacement", (
    ("curr_block, None, before_start, after_start", "other_header, None, before_start, after_start"),
    ("curr_block, None, before_start, after_start", "curr_block, Some(other_carrier), before_start, after_start"),
    ("curr_block, None, before_start, after_start", "curr_block, None, replacement, after_start"),
))
def test_block_start_carrier_delegate_preserves_original_callers(original: str, replacement: str) -> None:
    """The ordinary caller delegates once with its original header and continuations."""
    source = guard.read(STATE_PATH)
    guard.require_block_start_enactment_phases(source)
    assert source.count(original) == 1
    changed = source.replace(original, replacement, 1)
    with pytest.raises(RuntimeError, match="start phases"):
        guard.require_block_start_enactment_phases(changed)



@pytest.mark.parametrize("replacement", (
    "StateBlockStartError::Storage(reason)",
    "StateBlockStartError::Stage(reason)",
))
def test_block_start_due_execution_keeps_original_local_deferral(replacement: str) -> None:
    """Due effect and failure-recorder resource refusals retain their local class."""
    source = guard.read(STATE_PATH)
    guard.require_block_start_enactment_phases(source)
    declaration = "    fn apply_block_start_parliament_enactments<E: std::fmt::Debug>("
    due = guard.rust_item(source, declaration, STATE_PATH)
    original = "StateBlockStartError::ExecutionDeferred(reason)"
    assert due.count(original) == 2
    changed = source.replace(due, due.replace(original, replacement, 1), 1)
    with pytest.raises(RuntimeError, match="start phases"):
        guard.require_block_start_enactment_phases(changed)



@pytest.mark.parametrize("path,declaration,original,replacement", (
    (FEE_BOUNDARY_PATHS[0], "pub(crate) fn enforce_opaque_deferred_instruction_views<'a>(",
     "transaction_attempt_rejection(\n            stx,\n            error.map_rejection(",
     "discard_original_authority_refusal(\n            stx,\n            error.map_rejection("),
    (FEE_BOUNDARY_PATHS[0], "fn transaction_attempt_rejection(",
     "state.defer_execution(reason)", "reject_local_capacity(reason)"),
    (FEE_BOUNDARY_PATHS[0], "pub(crate) fn enforce_opaque_deferred_instruction_groups(",
     ".map(move |instruction| (authority, instruction))",
     ".filter(|_| false).map(move |instruction| (authority, instruction))"),
    (FEE_BOUNDARY_PATHS[0], "pub(crate) fn enforce_opaque_deferred_instruction_views<'a>(",
     "groups.clone().map(|(_, instruction)| instruction)",
     "groups.clone().filter(|_| false).map(|(_, instruction)| instruction)"),
    (FEE_BOUNDARY_PATHS[0], "pub(crate) fn enforce_opaque_deferred_instruction_views<'a>(",
     "error.map_rejection(TransactionRejectionReason::Validation)",
     "Attempt::Rejected(TransactionRejectionReason::Validation(error))"),
    (FEE_BOUNDARY_PATHS[1], "pub fn reject_opaque_instruction_authority<'a>(",
     "live_proposal_instructions_for_approval(state_transaction, approve)", "Ok(None)"),
    (FEE_BOUNDARY_PATHS[1], "pub fn reject_opaque_instruction_authority<'a>(",
     "error.map_rejection(|error|", "Attempt::Rejected(|error|"),
    (FEE_BOUNDARY_PATHS[1], "fn reject_opaque_committee_operations_with<'a, F>(",
     "Err(Attempt::Deferred(reason)) => return Err(Attempt::Deferred(reason))",
     "Err(Attempt::Deferred(_)) => None"),
    (FEE_BOUNDARY_PATHS[1], "fn reject_opaque_committee_operations_with<'a, F>(",
     "Err(Attempt::Rejected(_)) => None", "Err(Attempt::Rejected(_)) => return Ok(())"),
    (FEE_BOUNDARY_PATHS[6], "pub(crate) fn multisig_instruction_attempt(",
     "norito::core::classify_decode_attempt", "unobserved_decode"),
    (FEE_BOUNDARY_PATHS[6], "pub(crate) fn multisig_instruction_attempt(",
     "multisig_instruction_decode_attempt(", "ordinary_instruction_decode_attempt("),
    (FEE_BOUNDARY_PATHS[6], "pub(crate) fn multisig_instruction_attempt(",
     "std::convert::identity", "|_| ()"),
    (FEE_BOUNDARY_PATHS[6], "pub(crate) fn multisig_instruction_attempt(",
     "canonical_decode_attempt_error(", "discard_attempt_error("),
    (FEE_BOUNDARY_PATHS[1], "fn reject_opaque_committee_operations_with<'a, F>(",
     "error.map_rejection(|error|", "Attempt::Rejected(|error|"),
    (FEE_BOUNDARY_PATHS[1], "fn reject_opaque_committee_operations_with<'a, F>(",
     "instructions.iter(),", "[].iter(),"),
))
def test_signed_staking_authority_retains_original_deferred_live_reads(
    path: str, declaration: str, original: str, replacement: str,
) -> None:
    """Every actual instruction is checked and only completed errors are reclassified."""
    sources = _fee_boundary_sources()
    _check_fee_boundary(sources)
    body = guard.rust_item(sources[path], declaration, path)
    assert original in body
    sources[path] = sources[path].replace(body, body.replace(original, replacement, 1), 1)
    sources[path] += "\n/* " + original + " */\n"
    with pytest.raises(RuntimeError):
        _check_fee_boundary(sources)


def test_signed_staking_authority_precedes_optional_fee_policy_resolution() -> None:
    """Moving the real guard behind optional policy lookup must not pass by spelling."""
    sources = _fee_boundary_sources()
    _check_fee_boundary(sources)
    path = FEE_BOUNDARY_PATHS[0]
    body = guard.rust_item(sources[path], "pub(crate) fn enforce_opaque_deferred_instruction_views<'a>(", path)
    guard_call = ("crate::deferred_authority::reject_opaque_instruction_authority(\n"
                  "        groups.clone().map(|(_, instruction)| instruction),\n"
                  "        stx,\n"
                  "    )\n"
                  "    .map_err(|error| {\n"
                  "        transaction_attempt_rejection(\n"
                  "            stx,\n"
                  "            error.map_rejection(TransactionRejectionReason::Validation),\n"
                  "        )\n"
                  "    })?;")
    policy_call = ("let registry = validated_policy_registry(stx)\n"
                   "        .map_err(|error| transaction_attempt_rejection(stx, error))?;")
    assert body.count(guard_call) == body.count(policy_call) == 1
    reordered = body.replace(guard_call, "", 1).replace(policy_call, policy_call + guard_call, 1)
    sources[path] = sources[path].replace(body, reordered, 1)
    with pytest.raises(RuntimeError):
        _check_fee_boundary(sources)


@pytest.mark.parametrize("old,new", (
    ("let peers = current.committee.iter().map(|seat| &seat.validator);",
     "let peers = foreign.committee.iter().map(|seat| &seat.validator);"),
    ("let peers = current.committee.iter().map(|seat| &seat.validator);",
     "let peers = current.committee.iter().rev().map(|seat| &seat.validator);"),
    ("network_id: current.network_id,", "network_id: record.session.network_id,"),
    ("network_id: current.network_id,\n        session_id: pulse.session_id,",
     "network_id: current.network_id,\n        session_id: record.session.session_id,"),
    ("        roster_hash,", "        roster_hash: record.session.roster_hash,"),
    ("transcript_hash: record.session.transcript_hash,", "transcript_hash: foreign.transcript_hash,"),
    ("let session = &record.session;", "let session = &foreign.session;"),
    ("session\n        .check_binding(&binding)\n        .map_err(|error| error.to_string())?;", ""),
    (".check_binding(&binding)", ".check_binding(&foreign_binding)"),
    ("        session,\n        &pulse,", "        foreign_session,\n        &pulse,"),
))
def test_beacon_capture_requires_original_borrowed_roster_and_current_seal(old: str, new: str) -> None:
    """A sealed graph still needs every current external identity before proof verification."""
    sources = _beacon_sources()
    guard.require_parliament_beacon_requirement(*sources.values())
    path = guard.EPOCH_BEACON_PATH
    body = guard.rust_item(sources[path], "pub fn capture(", path)
    assert body.count(old) == 1
    sources[path] = sources[path].replace(body, body.replace(old, new, 1), 1)
    sources[path] += "\n/* " + old + " */\n"
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_parliament_beacon_requirement(*sources.values())


@pytest.mark.parametrize("path,declaration,old,new", (
    (guard.BEACON_ROSTER_PATH, "pub(crate) fn authenticated_global_threshold_beacon_roster_hash_iter_v1<",
     "let count = roster.len();", "let count = usize::from(session.committee_size);"),
    (guard.BEACON_ROSTER_PATH, "pub(crate) fn authenticated_global_threshold_beacon_roster_hash_iter_v1<",
     "session.roster_hash != roster_hash", "false"),
    (guard.BEACON_ROSTER_PATH, "pub(crate) fn authenticated_global_threshold_beacon_roster_hash_iter_v1<",
     "usize::from(session.committee_size) != count", "false"),
    (guard.BEACON_ROSTER_PATH, "pub(crate) fn authenticated_global_threshold_beacon_roster_hash_iter_v1<",
     "global_threshold_beacon_roster_hash_iter_v1(roster)", "global_threshold_beacon_roster_hash_iter_v1(foreign)"),
    (guard.BEACON_ROSTER_PATH, "pub fn global_threshold_beacon_roster_hash_iter_v1<",
     "validation::RosterIter(roster)", "validation::RosterIter(roster.rev())"),
    (guard.BEACON_ROSTER_CODEC_PATH, "impl<'a, I> norito::core::SerializePayload for RosterIter<I>",
     "writer, self.0.clone()", "writer, self.0.clone().skip(1)"),
    (guard.BEACON_SEALED_SESSION_PATH, "    pub fn check_binding(",
     "validate_binding(self.record(), expected)", "Ok(())"),
    (guard.BEACON_SEALED_SESSION_PATH, "    pub fn check_binding(",
     "validate_binding(self.record(), expected)", "validate_binding(foreign.record(), expected)"),
    (guard.BEACON_SEALED_SESSION_PATH, "fn validate_binding(",
     "source.network_id != expected.network_id", "false"),
    (guard.BEACON_SEALED_SESSION_PATH, "fn validate_binding(",
     "source.session_id != expected.session_id", "false"),
    (guard.BEACON_SEALED_SESSION_PATH, "fn validate_binding(",
     "source.roster_hash != expected.roster_hash", "false"),
    (guard.BEACON_SEALED_SESSION_PATH, "fn validate_binding(",
     "source.transcript_hash != expected.transcript_hash", "false"),
))
def test_borrowed_beacon_helpers_preserve_exact_source_cardinality_and_binding(
    path: str, declaration: str, old: str, new: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Neither iterator cardinality/bytes nor the immutable graph recheck can be bypassed."""
    guard.require_borrowed_beacon_roster_and_sealed_binding()
    source = guard.read(path)
    body = guard.rust_item(source, declaration, path)
    assert body.count(old) == 1
    changed = source.replace(body, body.replace(old, new, 1), 1) + "\n/* " + old + " */\n"
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda target: changed if target == path else original_read(target))
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_borrowed_beacon_roster_and_sealed_binding()


def test_validator_boundary_keeps_complete_original_generation_and_credentials() -> None:
    """Current boundary admission checks the frozen preparation and is wired into main."""
    path = "crates/iroha_core/src/state/validator_committee.rs"
    guard.require_validator_committee_boundary(guard.read(path))
    calls = [node.func.id for node in ast.walk(ast.parse(inspect.getsource(guard.main)))
             if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)]
    assert calls.count("require_validator_committee_boundary") == 1


@pytest.mark.parametrize("original,replacement", (
    ("context.validate_preparation(&transition.preparation)?;",
     "context.validate_preparation(&foreign.preparation)?;"),
    ("validate_readiness_policy(context.authorization.beacon, &transition)?;",
     "validate_readiness_policy(foreign.authorization.beacon, &transition)?;"),
    ("if context.authorization.beacon != BeaconEpochBindingV1::PqV1", "if false"),
    ("!= Some(previous.session_id)", "!= Some(foreign.session_id)"),
    (".get(&credentials.beacon.session_id)", ".get(&foreign.beacon.session_id)"),
))
def test_validator_boundary_rejects_substituted_generation_or_credentials(
    original: str, replacement: str,
) -> None:
    """Activation cannot validate a foreign generation or select foreign beacon credentials."""
    path = "crates/iroha_core/src/state/validator_committee.rs"
    source = guard.read(path)
    guard.require_validator_committee_boundary(source)
    boundary = guard.rust_item(
        source, "    pub(crate) fn finalize_validator_committee_boundary(", path,
    )
    assert boundary.count(original) == 1
    changed = source.replace(boundary, boundary.replace(original, replacement, 1), 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_validator_committee_boundary(changed)


@pytest.mark.parametrize("path,original,replacement", (
    ("crates/iroha_data_model/src/sumeragi/epoch.rs",
     "preparation.validate_against_preparing_authorization(&self.authorization)?;",
     "preparation.validate_against_preparing_authorization(&foreign.authorization)?;"),
    ("crates/iroha_data_model/src/sumeragi/epoch.rs",
     "committee_algorithm(&preparation.committee)?", "committee_algorithm(&foreign.committee)?"),
    ("crates/iroha_core/src/state/validator_committee.rs",
     "transition.credentials.is_some() || !transition.readiness.is_empty()\n", "false\n"),
    ("crates/iroha_core/src/state/validator_committee.rs",
     "        !transition.pq_readiness.is_empty()\n", "        false\n"),
))
def test_validator_boundary_preserves_preparation_and_readiness_owners(
    path: str, original: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Do not accept a stale generation or readiness for the other beacon policy."""
    original_read = guard.read
    source = original_read(path)
    assert source.count(original) == 1
    changed = source.replace(original, replacement, 1)
    monkeypatch.setattr(guard, "read", lambda target: changed if target == path else original_read(target))
    committee = guard.read("crates/iroha_core/src/state/validator_committee.rs")
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_validator_committee_boundary(committee)


@pytest.mark.parametrize("old,new", (
    ("let target_roster = preparation.committee.iter().map(|seat| &seat.validator);",
     "let target_roster = foreign.committee.iter().map(|seat| &seat.validator);"),
    ("let target_roster = preparation.committee.iter().map(|seat| &seat.validator);",
     "let target_roster = preparation.committee.iter().rev().map(|seat| &seat.validator);"),
    ("authenticated_global_threshold_beacon_roster_hash_iter_v1(&record.session, target_roster)",
     "authenticated_global_threshold_beacon_roster_hash_iter_v1(&record.session, foreign_roster)"),
))
def test_beacon_finalization_uses_complete_original_frozen_roster(old: str, new: str) -> None:
    """The target binding must come from the complete ordered authenticated preparation."""
    path = "crates/iroha_core/src/state/validator_committee.rs"
    source = guard.read(path)
    guard.require_beacon_finalization_roster(source)
    assert source.count(old) == 1
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_beacon_finalization_roster(source.replace(old, new, 1))

@pytest.mark.parametrize("original,replacement", (
    ("epoch: **epoch,", "epoch: EpochConfig::default(),"),
    ("params: *params,", "params: ChainParams::default(),"),
    ("committee_digest: committee_digest(committee),", "committee_digest: Hash::new([]),"),
    ("instance: source.instance(),", "instance: [0; 32],"),
    ("height: source.height(),", "height: 1,"),
    ("block_hash: source.block_hash(),", "block_hash: [0; 32],"),
    ("writer.write_all(iroha_sumeragi::preimage::TAG_COMMITTEE)?;", ""),
    ("&u32::try_from(committee.n())", "&u32::try_from(1_usize)"),
    ("for key in committee.members() {", "for key in committee.members().take(1) {"),
    ("&u16::try_from(bytes.len())", "&u16::try_from(1_usize)"),
    ("writer.write_all(bytes)?;", "writer.write_all(&[])?;"),
))
def test_completed_replay_compact_source_rejects_every_identity_substitution(
    original: str, replacement: str,
) -> None:
    """Graph retirement cannot omit configuration or any canonical committee byte."""
    source = guard.read("crates/iroha_core/src/sumeragi/executor/replay.rs")
    guard.require_completed_replay_source(source)
    assert source.count(original) == 1
    with pytest.raises(RuntimeError, match="complete"):
        guard.require_completed_replay_source(source.replace(original, replacement, 1))


@pytest.mark.parametrize("original,replacement", (
    ("if let PublicationError::RecoveryRequired(reason) = &error {", "if let reason = &error {"),
    ("            return Err(error);", "            return Err(PublicationError::Retryable(error.to_string()));"),
    ("source: ReplaySource::capture(&live.source),", "source: ReplaySource::capture(block.source()),"),
))
def test_replay_retirement_preserves_typed_original_refusal_and_published_source(
    original: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Retirement pressure stays typed; only its actual published owner supplies the receipt."""
    path = "crates/iroha_core/src/sumeragi/executor/replay.rs"
    state = guard.read(STATE_PATH)
    guard.require_parliament_commit_publication(state)
    source = guard.read(path)
    assert source.count(original) == 1
    changed = source.replace(original, replacement, 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda target:
                        changed if target == path else original_read(target))
    with pytest.raises(RuntimeError, match=path):
        guard.require_parliament_commit_publication(state)


@pytest.mark.parametrize("original,replacement", (
    ("_da_rewind_releases: da_rewind_releases,", "_da_rewind_releases: replacement_releases,"),
    ("_read_releases: StateViewReleases::new(self),", "_read_releases: StateViewReleases::new(other),"),
))
def test_start_construction_keeps_original_da_and_state_reader_release_owners(
    original: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Outlined construction retains both original release owners before the armed handoff."""
    path = CONSTRUCTION_PATH
    state = guard.read(STATE_PATH)
    guard.require_block_start_construction(state)
    source = guard.read(path)
    assert source.count(original) == 1
    changed = source.replace(original, replacement, 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda target:
                        changed if target == path else original_read(target))
    with pytest.raises(RuntimeError, match="original writers"):
        guard.require_block_start_construction(state)


def _main_calls(name: str) -> int:
    body = ast.parse(inspect.getsource(guard.main))
    return [node.func.id for node in ast.walk(body)
            if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)].count(name)


SUMERAGI_ROOT = guard.SUMERAGI_MODULE_ROOT
LANE_EXECUTOR_PATH = "crates/iroha_core/src/sumeragi/lanes/executor.rs"
GOVERNANCE_READ = (
    "\nfn governance_demand(world: &impl WorldReadOnly) -> bool {\n"
    "    world.parliament_required_beacon_pulse_slots().iter().next().is_some()\n}\n"
)


def test_sumeragi_driver_reads_no_parliament_state_and_is_connected() -> None:
    """Every production module of the node driver is scanned; test modules are not."""
    sources = guard.sumeragi_sources()
    guard.require_sumeragi_parliament_isolation(sources)
    assert _main_calls("require_sumeragi_parliament_isolation") == 1
    modules = guard.sumeragi_production_modules(sources)
    for path in (
        SUMERAGI_ROOT, guard.EPOCH_BEACON_PATH, guard.BEACON_PRODUCER_PATH,
        guard.BEACON_READINESS_PATH, LANE_EXECUTOR_PATH, guard.SCHEDULE_EXECUTION_PATH,
    ):
        assert path in modules
    for path in (
        guard.BEACON_PRODUCER_TESTS_PATH, guard.BEACON_EXECUTION_TESTS_PATH,
        "crates/iroha_core/src/sumeragi/test_chain.rs",
        "crates/iroha_core/src/sumeragi/executor_publication_tests.rs",
    ):
        assert path in sources and path not in modules
    # The single live identifier is the hook's index read; inline test modules are blank.
    assert guard.parliament_identifiers(modules[guard.EPOCH_BEACON_PATH]) == (
        "parliament_required_beacon_pulse_slots",
    )
    assert "root_scope_tests" not in modules[guard.EPOCH_BEACON_PATH]


@pytest.mark.parametrize("path", (
    LANE_EXECUTOR_PATH, guard.SCHEDULE_EXECUTION_PATH, guard.BEACON_PRODUCER_PATH,
    guard.BEACON_READINESS_PATH, guard.EPOCH_BEACON_PATH, SUMERAGI_ROOT,
    "crates/iroha_core/src/sumeragi/epoch_beacon/control.rs",
))
def test_sumeragi_driver_rejects_a_parliament_read_in_any_production_module(path: str) -> None:
    """A governance accessor, field or type in live driver code is refused wherever it is."""
    for addition in (
        GOVERNANCE_READ,
        "\nfn attempts(world: &World) -> usize {\n    world.parliament_attempts.len()\n}\n",
        "\ntype Pending = crate::governance::parliament::ParliamentAttemptStateV1;\n",
        "\n#[cfg(test)]\nfn probe(world: &World) -> usize {\n"
        "    world.parliament_attempts.len()\n}\n",
    ):
        sources = guard.sumeragi_sources()
        sources[path] += addition
        with pytest.raises(RuntimeError, match=re.escape(path) + ".*must not read governance"):
            guard.require_sumeragi_parliament_isolation(sources)


@pytest.mark.parametrize("path,addition", (
    (LANE_EXECUTOR_PATH, "\n// world.parliament_attempts() is governance-local.\n"),
    (LANE_EXECUTOR_PATH, '\nconst NOTE: &str = "parliament_required_beacon_pulse_slots";\n'),
    (LANE_EXECUTOR_PATH,
     "\n#[cfg(test)]\nmod governance_fixture_tests {\n    use super::*;\n"
     "    fn rows(world: &World) -> usize {\n        world.parliament_attempts.len()\n    }\n}\n"),
    (guard.BEACON_PRODUCER_TESTS_PATH, GOVERNANCE_READ),
    (guard.BEACON_EXECUTION_TESTS_PATH, GOVERNANCE_READ),
    ("crates/iroha_core/src/sumeragi/test_chain.rs", GOVERNANCE_READ),
))
def test_sumeragi_driver_scan_ignores_comments_literals_and_test_modules(
    path: str, addition: str,
) -> None:
    """Comments, literals, inline test modules and test-gated files are not production."""
    sources = guard.sumeragi_sources()
    sources[path] += addition
    guard.require_sumeragi_parliament_isolation(sources)


@pytest.mark.parametrize("gate,rejected", (
    ("", True),
    ("pub(crate) ", True),
    ('#[cfg(feature = "telemetry")]\n', True),
    ("#[cfg(not(test))]\n", True),
    ("#[allow(dead_code)]\n", True),
    ("#[cfg(test)]\n", False),
    ('#[cfg(any(test, feature = "iroha-core-tests"))]\n', False),
))
def test_sumeragi_driver_scan_follows_declarations_not_file_names(
    gate: str, rejected: bool,
) -> None:
    """A module is test-only by its `cfg` gate; a test-like file name hides nothing."""
    sources = guard.sumeragi_sources()
    module = "crates/iroha_core/src/sumeragi/governance_demand_tests.rs"
    assert module not in sources
    sources[module] = "//! Demand.\nuse crate::state::WorldReadOnly;\n" + GOVERNANCE_READ
    declaration = "mod governance_demand_tests;\n"
    sources[SUMERAGI_ROOT] += "\n" + gate + declaration
    if rejected:
        with pytest.raises(RuntimeError, match=re.escape(module)):
            guard.require_sumeragi_parliament_isolation(sources)
    else:
        guard.require_sumeragi_parliament_isolation(sources)


@pytest.mark.parametrize("attribute", (
    '#[path = "../state/absent.rs"]',
    '#[path = "/outside.rs"]',
    '#[path = "other.rs"]\n#[path = "hidden.rs"]',
    '#[cfg_attr(feature = "telemetry", path = "hidden.rs")]',
    '#[path = "hi dden.rs"]',
))
def test_sumeragi_driver_refuses_unresolved_or_ambiguous_paths(attribute: str) -> None:
    """Unreviewed paths must not silently fall back to a sibling module."""
    sources = {SUMERAGI_ROOT: f"{attribute}\nmod other;",
               guard.SUMERAGI_SOURCE_DIR + "/other.rs": "",
               guard.SUMERAGI_SOURCE_DIR + "/hidden.rs": ""}
    with pytest.raises(RuntimeError, match="production module"):
        guard.sumeragi_production_modules(sources)


def test_sumeragi_driver_scan_refuses_unresolved_modules_and_textual_includes() -> None:
    """Nothing can leave the scan through a missing file, a path override or an include."""
    sources = guard.sumeragi_sources()
    sources[SUMERAGI_ROOT] += "\nmod absent_governance_owner;\n"
    with pytest.raises(RuntimeError, match="cannot resolve production module"):
        guard.require_sumeragi_parliament_isolation(sources)

    sources = guard.sumeragi_sources()
    hidden = "crates/iroha_core/src/sumeragi/hidden/owner.rs"
    sources[hidden] = GOVERNANCE_READ
    sources[SUMERAGI_ROOT] += '\n#[path = "hidden/owner.rs"]\nmod relocated;\n'
    with pytest.raises(RuntimeError, match=re.escape(hidden)):
        guard.require_sumeragi_parliament_isolation(sources)

    sources = guard.sumeragi_sources()
    sources[LANE_EXECUTOR_PATH] += '\ninclude!("governance_demand.rs");\n'
    with pytest.raises(RuntimeError, match="textual include"):
        guard.require_sumeragi_parliament_isolation(sources)

    sources = guard.sumeragi_sources()
    del sources[guard.BEACON_READINESS_PATH]
    with pytest.raises(RuntimeError, match="cannot resolve production module"):
        guard.require_sumeragi_parliament_isolation(sources)

    sources = guard.sumeragi_sources()
    declaration = "mod readiness;"
    producer = sources[guard.BEACON_PRODUCER_PATH]
    assert producer.count(declaration) == 1
    sources[guard.BEACON_PRODUCER_PATH] = producer.replace(
        declaration, "#[cfg(test)]\n" + declaration, 1
    )
    with pytest.raises(RuntimeError, match="left the scanned production modules"):
        guard.require_sumeragi_parliament_isolation(sources)


def test_production_rust_blanks_only_inline_test_modules() -> None:
    """Offsets are kept; a test function, a mutation hook and a `not` block stay visible."""
    source = (
        "fn live() { a(); }\n#[cfg(test)]\nfn probe() { b(); }\n"
        '#[cfg(all(test, mutation = "X"))]\n{ c(); }\n'
        "#[cfg(test)]\npub(crate) mod tests {\n    fn hidden() { d(\"}\"); }\n}\n"
        "#[cfg(test)]\nmod declared;\nfn tail() { e(); }\n"
    )
    code = guard.production_rust(source)
    assert len(code) == len(source) and code.count("\n") == source.count("\n")
    for token, present in (("a()", True), ("b()", True), ("c()", True), ("d(", False),
                           ("hidden", False), ("mod declared;", True), ("e()", True)):
        assert (token in code) is present
    with pytest.raises(RuntimeError, match="unclosed inline Rust test module"):
        guard.production_rust("#[cfg(test)]\nmod tests {\n    fn open() {\n")


EVIDENCE_PATHS = (
    guard.BEACON_EXECUTION_TESTS_PATH, guard.RESTORE_TESTS_PATH,
    guard.SORTITION_ISI_TESTS_PATH, guard.MUTATION_GATE_PATH, guard.SUMERAGI_SPEC_PATH,
)
KILL_TEST = f"fn {guard.HC224_KILL_TEST}() {{"
NPOS_TEST = "fn npos_boundary_pulse_stays_mandatory_with_or_without_pending_parliament_slots() {"
RESTORE_VETO_TEST = "fn restore_accepts_pulse_at_a_slot_a_pending_sortition_election_names() {"
RESTORE_WAIT_TEST = "fn world_snapshot_roundtrip_keeps_a_pulse_wait_on_its_exact_slot() {"
RESTORE_PAST_TEST = (
    "fn world_snapshot_roundtrip_past_an_unserved_slot_keeps_the_request_on_that_slot() {"
)
ROTATION_TEST = (
    "fn parliament_sortition_consumes_the_slot_pulse_under_its_retained_session_after_rotation() {"
)
EVIDENCE_TESTS = (
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST),
    (guard.BEACON_EXECUTION_TESTS_PATH, NPOS_TEST),
    (guard.RESTORE_TESTS_PATH, RESTORE_VETO_TEST),
    (guard.RESTORE_TESTS_PATH, RESTORE_WAIT_TEST),
    (guard.RESTORE_TESTS_PATH, RESTORE_PAST_TEST),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST),
)


def _evidence_sources() -> dict[str, str]:
    return {path: guard.read(path) for path in EVIDENCE_PATHS}


def _check_evidence(sources: dict[str, str]) -> None:
    guard.require_parliament_pulse_isolation_evidence(
        *(sources[path] for path in EVIDENCE_PATHS)
    )


def test_parliament_pulse_isolation_evidence_baseline_and_entrypoint() -> None:
    """The kill test, the NPoS, restore and rotation tests and both HC224 rows are bound."""
    _check_evidence(_evidence_sources())
    assert _main_calls("require_parliament_pulse_isolation_evidence") == 1


@pytest.mark.parametrize("path,declaration,old,new", (
    # HC224 kill test, in the order of its decisive assertions.
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST, "const SLOT: u64 = 9;", "const SLOT: u64 = 8;"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "let mut chain = prefix();", "let mut chain = npos_prefix(8);"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "        admit(target, attempt.clone());\n", ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "                BTreeSet::from([attempt_id])\n            )],\n"
     '            "admission derives the governance-local index row"',
     "                BTreeSet::new()\n            )],\n"
     '            "admission derives the governance-local index row"'),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "        assert_sortition_awaits(target, attempt_id, SLOT);\n", ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "            .active_global_beacon_key_session()\n            .is_none()",
     "            .active_global_beacon_key_session()\n            .is_some()"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "    assert_no_demand_at_next_height(&chain);\n    {\n", "    {\n"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "                    .drive(&view, &custody.context, applied)\n"
     "                    .unwrap()\n                    .is_none()",
     "                    .drive(&view, &custody.context, applied)\n"
     "                    .is_err()"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "            assert!(producer.active.is_none());\n", ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     ".all(|count| count.load(Ordering::SeqCst) == 0)", ".all(|_| true)"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "    let ninth = commit_unrelated_work(&mut chain);\n    assert_eq!(chain.height(), SLOT);\n"
     "    assert_no_pulse(&chain);\n",
     "    let ninth = commit_unrelated_work(&mut chain);\n    assert_eq!(chain.height(), SLOT);\n"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "    assert_no_pulse(&chain);\n    assert_sortition_awaits(&chain, attempt_id, SLOT);\n"
     "    assert_eq!(slot_index(&chain), index);\n\n",
     "    assert_no_pulse(&chain);\n    assert_eq!(slot_index(&chain), index);\n\n"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "    invalid(\n        &mut executor_in(\n"
     "            &custody.chain,\n"
     "            ConsensusMode::Permissioned,\n"
     "            ninth.block().header().creation_time(),\n"
     "        ),\n"
     "        &custody.chain,\n        &unrequested,\n    );\n", "    let _ = &unrequested;\n"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "control::encode(Some(genuine_pulse_at_next_height(&custody, &custody.chain)).as_ref())",
     "control::encode(None)"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "Ok(Some(ExecOutcome::Valid { .. }))", "Ok(Some(_))"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "        commit_unrelated_work(&mut chain);\n        assert_no_pulse(&chain);\n",
     "        commit_unrelated_work(&mut chain);\n"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "    while chain.height() + 1 < release {\n        assert_no_demand_at_next_height(&chain);\n",
     "    while chain.height() + 1 < release {\n"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "chain.height() - SLOT >= 12", "chain.height() - SLOT >= 0"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "        .replay_from(&chain)\n", "        .replay_from(&replay_source)\n"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "            replay.committed(height).result(),\n            chain.committed(height).result()",
     "            chain.committed(height).result(),\n            chain.committed(height).result()"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "    assert_sortition_awaits(&replay, attempt_id, SLOT);\n", ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "    assert_no_pulse(&replay);\n", ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "    let index = slot_index(&chain);\n",
     "    let index = slot_index(&chain);\n    if index.len() == 1 {\n        return;\n    }\n"),
    # The helpers that carry those assertions.
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn admit(",
     ".put_parliament_attempt(attempt)", ".unchecked_parliament_attempt(attempt)"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn slot_index(",
     ".parliament_required_beacon_pulse_slots()", ".parliament_certified_enactments()"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn assert_sortition_awaits(",
     "BodyElectionAttemptStatusV1::AwaitingPulse", "BodyElectionAttemptStatusV1::NoRoster"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn assert_sortition_awaits(",
     "(logical_session(chain), slot),", "(election.request.beacon_session_id, slot),"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn assert_sortition_awaits(",
     "election.request.pulse_height\n", "slot\n"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn assert_sortition_awaits(",
     "    for body in [ParliamentBody::RulesCommittee, ParliamentBody::PolicyJury] {",
     "    for body in [] {"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn assert_no_pulse(",
     "    assert!(view.world().global_beacon_pulses().iter().next().is_none());\n", ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn assert_no_pulse(",
     "            .global_beacon_pulse_slots()\n            .iter()\n            .next()\n"
     "            .is_none()",
     "            .global_beacon_pulse_slots()\n            .iter()\n            .next()\n"
     "            .is_some()"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn assert_no_demand_at_next_height(",
     "            !super::super::super::required(", "            super::super::super::required("),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn assert_no_demand_at_next_height(",
     "NativeBeaconProducer::new(chain.instance(), Some(key), None)",
     "NativeBeaconProducer::new(chain.instance(), None, None)"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn assert_no_demand_at_next_height(",
     '            .expect("a governance slot is no source failure")\n            .is_none()',
     "            .is_err()"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn assert_no_demand_at_next_height(",
     '    assert!(producer.active.is_none(), "no signing round is opened");\n', ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn assert_no_demand_at_next_height(",
     "    let height = chain.height() + 1;\n",
     "    let height = chain.height() + 1;\n    if height > 9 {\n        return;\n    }\n"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn commit_unrelated_work(",
     "    assert!(stored.header().unwrap().control_witness.is_empty());\n", ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn commit_unrelated_work(",
     "    assert_eq!(stored.commitment().beacon, None);\n", ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn commit_unrelated_work(",
     "    assert!(stored.block().has_consensus_work());\n", ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn commit_unrelated_work(",
     ".is_some_and(|(_, output)| output.result.is_ok())", ".is_some()"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn invalid(",
     "Ok(Some(ExecOutcome::Invalid))", "Ok(Some(_))"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn invalid(",
     "executor.execute(candidate, &hash, false)", "executor.execute(candidate, &hash, true)"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     ".execute(&requested_nothing, &hash, false)",
     ".execute(&requested_nothing, &hash, true)"),
    # The native obligation with or without a pending slot.
    (guard.BEACON_EXECUTION_TESTS_PATH, NPOS_TEST,
     'assert!(refusal.contains("Invalid"), "{refusal}");',
     'assert!(refusal.contains(""), "{refusal}");'),
    (guard.BEACON_EXECUTION_TESTS_PATH, NPOS_TEST,
     "            Ok(_) => panic!(", "            Ok(_) => return (fixture, pulse),\n            #[cfg(any())]\n            Ok(_) => panic!("),
    (guard.BEACON_EXECUTION_TESTS_PATH, NPOS_TEST,
     "        assert_eq!(stored.commitment().beacon, Some(pulse));\n", ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, NPOS_TEST,
     "let mut chain = npos_prefix(4);", "let mut chain = npos_prefix(8);"),
    (guard.BEACON_EXECUTION_TESTS_PATH, NPOS_TEST,
     "            3,\n            3,\n            NPOS_EPOCH_LENGTH_BLOCKS,",
     "            3,\n            6,\n            NPOS_EPOCH_LENGTH_BLOCKS,"),
    (guard.BEACON_EXECUTION_TESTS_PATH, NPOS_TEST, "assert_eq!(slot, 9,", "assert_eq!(slot, 6,"),
    (guard.BEACON_EXECUTION_TESTS_PATH, NPOS_TEST, "    admit(&chain, attempt);\n", ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, NPOS_TEST,
     "                !super::super::super::required(", "                super::super::super::required("),
    (guard.BEACON_EXECUTION_TESTS_PATH, NPOS_TEST,
     "    let (present, pulse) = mandatory_at_nine(seeded(chain));",
     "    let (present, pulse) = (seeded(chain), plain_pulse);"),
    (guard.BEACON_EXECUTION_TESTS_PATH, NPOS_TEST,
     "    assert_sortition_awaits(&present.chain, attempt_id, 9);\n", ""),
    (guard.BEACON_EXECUTION_TESTS_PATH, NPOS_TEST,
     ".verified_pulse(logical_session(&present.chain), 9),",
     ".verified_pulse(logical_session(&present.chain), 19),"),
    # Restore.
    (guard.RESTORE_TESTS_PATH, RESTORE_VETO_TEST,
     '            .expect("no Parliament state vetoes a finalized pulse at restart");',
     '            .expect_err("a finalized pulse conflicts with an unavailable slot");'),
    (guard.RESTORE_TESTS_PATH, RESTORE_VETO_TEST,
     "        world.global_beacon_pulses.insert(pulse.pulse_id, pulse);\n", ""),
    (guard.RESTORE_TESTS_PATH, RESTORE_VETO_TEST,
     "                pulse.height,\n            );\n", "                pulse.height + 1,\n            );\n"),
    (guard.RESTORE_TESTS_PATH, RESTORE_VETO_TEST,
     "        assert_eq!(election.request.pulse_height, pulse.height);\n", ""),
    (guard.RESTORE_TESTS_PATH, RESTORE_WAIT_TEST,
     ".validate_restored_height_v1(pulse_height + 1_000_000)",
     ".validate_restored_height_v1(pulse_height)"),
    (guard.RESTORE_TESTS_PATH, RESTORE_WAIT_TEST,
     "        assert_eq!(restored_attempt, &attempt);\n", ""),
    (guard.RESTORE_TESTS_PATH, RESTORE_WAIT_TEST,
     "            vec![(pulse_slot, BTreeSet::from([governance_attempt_id]))]\n", "            vec![]\n"),
    (guard.RESTORE_TESTS_PATH, RESTORE_WAIT_TEST,
     "            assert_eq!(election.request.pulse_height, pulse_height);\n", ""),
    (guard.RESTORE_TESTS_PATH, RESTORE_PAST_TEST,
     "const LATER_PULSE: u64 = 41;", "const LATER_PULSE: u64 = 9;"),
    (guard.RESTORE_TESTS_PATH, RESTORE_PAST_TEST,
     "        assert!(pulse_slot.1 + 12 < LATER_PULSE);\n", ""),
    (guard.RESTORE_TESTS_PATH, RESTORE_PAST_TEST,
     "                    pulse_slot\n                );",
     "                    later_slot\n                );"),
    (guard.RESTORE_TESTS_PATH, RESTORE_PAST_TEST, "        pending(restored_attempt);\n", ""),
    (guard.RESTORE_TESTS_PATH, RESTORE_PAST_TEST,
     '            .expect("a later pulse and an older unserved wait are consistent");',
     '            .expect_err("a later pulse and an older unserved wait conflict");'),
    (guard.RESTORE_TESTS_PATH, RESTORE_PAST_TEST,
     "            vec![(later_slot, pulse.pulse_id)]", "            vec![]"),
    (guard.RESTORE_TESTS_PATH, RESTORE_PAST_TEST,
     "            vec![(pulse_slot, BTreeSet::from([governance_attempt_id]))],",
     "            vec![(later_slot, BTreeSet::from([governance_attempt_id]))],"),
    (guard.RESTORE_TESTS_PATH, RESTORE_PAST_TEST,
     "            LATER_PULSE + 1_000_000,\n", ""),
    # Late consumption under the retained session.
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     "ParliamentPermissionlessProgressPhase::AwaitingPulse",
     "ParliamentPermissionlessProgressPhase::Drawing"),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     "let successor = session_b.pulse(anchor(slot_height), context);",
     "let successor = session_a.pulse(anchor(slot_height), context);"),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     "            .retire_global_beacon_key_session(pulse.session_id, ROTATION_HEIGHT)\n"
     '            .expect("retire session A");\n', ""),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     "assert!(old.is_active_at(slot_height) && !old.is_active_at(EXECUTION_HEIGHT));",
     "assert!(old.is_active_at(slot_height));"),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     '        "the retained historical session yields the same seed after the rotation"\n'
     "    );\n", '        "the retained historical session yields the same seed after the rotation"\n'
     "    );\n    if true {\n        return;\n    }\n"),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     "        Ok(seed)\n", "        Ok(successor_seed)\n"),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     "        assert!(awaiting_pulse(state_transaction));\n", ""),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     '            .expect_err("a substituted pulse never draws");', "            .unwrap();"),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     "    store(&mut state_transaction, successor);\n", ""),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     "        other_height.pulse_id,\n        MISMATCH,", "        other_height.pulse_id,\n        UNKNOWN,"),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     "    refused(&mut state_transaction, slot_height, [0xE3; 32], UNKNOWN);\n", ""),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     'const MISMATCH: &str = "does not match the persisted finalized beacon pulse";',
     'const MISMATCH: &str = "";'),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     "        BodyElectionAttemptStatusV1::Drawing\n", "        BodyElectionAttemptStatusV1::AwaitingPulse\n"),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     "        Some(seed),\n", "        Some(other_seed),\n"),
))
def test_parliament_pulse_isolation_evidence_rejects_a_lost_decisive_assertion(
    path: str, declaration: str, old: str, new: str,
) -> None:
    """Each decisive assertion stays in its own compiled owner; a comment is no assertion."""
    sources = _evidence_sources()
    body = guard.rust_item(sources[path], declaration, path)
    assert body.count(old) == 1, (declaration, old)
    sources[path] = sources[path].replace(body, body.replace(old, new, 1), 1)
    sources[path] += "\n/* " + old + " */\n"
    with pytest.raises(RuntimeError, match=re.escape(path)):
        _check_evidence(sources)


@pytest.mark.parametrize("path,declaration", EVIDENCE_TESTS)
@pytest.mark.parametrize("shape", (
    "removed", "commented", "#[ignore]", "#[cfg(any())]", "#[should_panic]",
))
def test_parliament_pulse_isolation_evidence_tests_stay_compiled(
    path: str, declaration: str, shape: str,
) -> None:
    """Deleting `#[test]`, or adding an attribute that disables or inverts it, is refused."""
    sources = _evidence_sources()
    attributed = re.compile(r"#\[test\]\n(?P<indent>[ \t]*)" + re.escape(declaration))
    matches = list(attributed.finditer(sources[path]))
    assert len(matches) == 1
    indent = matches[0].group("indent")
    replacement = {
        "removed": "", "commented": "// #[test]\n" + indent,
    }.get(shape, f"#[test]\n{indent}{shape}\n{indent}")
    sources[path] = (
        sources[path][:matches[0].start()] + replacement + declaration
        + sources[path][matches[0].end():]
    )
    with pytest.raises(RuntimeError, match="must be a compiled test"):
        _check_evidence(sources)


def test_parliament_pulse_restore_tests_stay_in_their_compiled_module() -> None:
    """The restore tests cannot survive in a module no test build compiles."""
    sources = _evidence_sources()
    path = guard.RESTORE_TESTS_PATH
    module = "#[cfg(test)]\nmod global_beacon_persistence_tests {"
    assert sources[path].count(module) == 1
    sources[path] = sources[path].replace(
        module, "#[cfg(any())]\nmod global_beacon_persistence_tests {", 1
    )
    with pytest.raises(RuntimeError, match="must stay a compiled test module"):
        _check_evidence(sources)


GATE_ROW = (
    '    m("HC224", "native pulse demand: treat a committed Parliament slot row as mandatory control",\n'
    f'      ["{guard.HC224_KILL_TEST_PATH}"]),\n'
)


@pytest.mark.parametrize("replacement", (
    "",
    GATE_ROW + GATE_ROW,
    GATE_ROW.replace(guard.HC224_KILL_TEST, "another_test"),
    GATE_ROW.replace('"]),', '",\n       "sumeragi::epoch_beacon::producer::tests::other"]),'),
    GATE_ROW.replace('m("HC224"', 'm("HC2240"'),
    "# " + GATE_ROW.replace("\n      ", " "),
    '    NOTE = """\n' + GATE_ROW + '    """\n',
    GATE_ROW.replace('"]),', '"], ["scenario"]),'),
))
def test_parliament_pulse_isolation_requires_one_hc224_gate_row(replacement: str) -> None:
    """The mutation gate holds exactly one HC224 row, killed by the named test alone."""
    sources = _evidence_sources()
    path = guard.MUTATION_GATE_PATH
    assert sources[path].count(GATE_ROW) == 1
    sources[path] = sources[path].replace(GATE_ROW, replacement, 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        _check_evidence(sources)


def test_parliament_pulse_isolation_requires_hc224_among_core_mutations() -> None:
    """The row is a Core mutation, not a row of another mutation table."""
    sources = _evidence_sources()
    path = guard.MUTATION_GATE_PATH
    moved = sources[path].replace(GATE_ROW, "", 1).replace(
        "\nMODEL_MUTATIONS = [\n", "\nMODEL_MUTATIONS = [\n" + GATE_ROW, 1
    )
    assert moved.count(GATE_ROW) == 1 and moved != sources[path]
    sources[path] = moved
    with pytest.raises(RuntimeError, match="must be a Core mutation row"):
        _check_evidence(sources)
    sources[path] = "def broken(:\n" + sources[path]
    with pytest.raises(RuntimeError, match="cannot parse the mutation gate"):
        _check_evidence(sources)


def _spec_row(sources: dict[str, str]) -> str:
    rows = [line for line in sources[guard.SUMERAGI_SPEC_PATH].splitlines()
            if line.startswith("| HC224 |")]
    assert len(rows) == 1
    return rows[0]


@pytest.mark.parametrize("mutation", (
    "removed", "duplicated", "other_test", "other_id", "no_site", "prose_mention",
))
def test_parliament_pulse_isolation_requires_one_hc224_spec_row(mutation: str) -> None:
    """Spec section 13.4 holds exactly one HC224 row naming the kill test."""
    sources = _evidence_sources()
    path = guard.SUMERAGI_SPEC_PATH
    row = _spec_row(sources)
    replacement = {
        "removed": "",
        "duplicated": row + "\n" + row,
        "other_test": row.replace(guard.HC224_KILL_TEST, "another_test"),
        "other_id": row.replace("| HC224 |", "| HC2240 |"),
        "no_site": row.replace("`epoch_beacon::required`", "`epoch_beacon`"),
        "prose_mention": row + "\n\nHC224 is also described elsewhere.",
    }[mutation]
    sources[path] = sources[path].replace(row, replacement, 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        _check_evidence(sources)


@pytest.mark.parametrize("path,declaration,anchor,replacement", (
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "    assert_no_pulse(&replay);\n",
     "    // assert_no_pulse(&chain); is repeated for the twin; return is only a word.\n"
     "    assert_no_pulse( &replay );\n"),
    (guard.BEACON_EXECUTION_TESTS_PATH, KILL_TEST,
     "    assert_eq!(chain.height(), SLOT);\n",
     "    assert_eq!(\n        chain.height(),\n        SLOT\n    ); /* commit_unrelated_work(&mut chain); */\n"),
    (guard.BEACON_EXECUTION_TESTS_PATH, "fn assert_no_pulse(",
     "    let view = chain.state().view();\n",
     "    let _note = \"assert!(view.world().global_beacon_pulses().iter().next().is_none());\";\n"
     "    let view = chain.state().view();\n"),
    (guard.RESTORE_TESTS_PATH, RESTORE_PAST_TEST,
     "        pending(restored_attempt);\n",
     "        // pending(restored_attempt); checks every election.\n"
     "        pending( restored_attempt );\n"),
    (guard.SORTITION_ISI_TESTS_PATH, ROTATION_TEST,
     "    store(&mut state_transaction, successor);\n",
     "    /* refused(&mut state_transaction, slot_height, successor.pulse_id, UNKNOWN); */\n"
     "    store(\n        &mut state_transaction,\n        successor\n    );\n"),
))
def test_parliament_pulse_isolation_evidence_accepts_comment_literal_and_layout_changes(
    path: str, declaration: str, anchor: str, replacement: str,
) -> None:
    """Comments, literals and whitespace are neither assertions nor lost pins."""
    sources = _evidence_sources()
    body = guard.rust_item(sources[path], declaration, path)
    assert body.count(anchor) == 1
    sources[path] = sources[path].replace(body, body.replace(anchor, replacement, 1), 1)
    _check_evidence(sources)


REDUCER_PATH = "crates/iroha_core/src/governance/parliament.rs"
PLANNER_PATH = "crates/iroha_core/src/governance/parliament/planner.rs"
WORLD_HOST_PATH = "crates/iroha_core/src/smartcontracts/isi/world_authority_host.rs"
SLOT_RULE_PATHS = (REDUCER_PATH, PLANNER_PATH, WORLD_PATH, WORLD_HOST_PATH)
ALIGNED = "pub const fn aligned_sortition_pulse_height_v1("
DERIVED = "    fn derived_sortition_generation_pulse_height_v1("
NEXT_SLOT = "    pub(crate) fn next_sortition_generation_pulse_height_v1("
ENSURE_SLOT = "    fn ensure_sortition_generation_pulse_height_v1("
RECHECK = "    fn invalid_sortition_generation_slots_v1("
CONSTRUCTOR = "    pub(crate) fn try_new_with_randomness_redraws_before_attempt("
VALIDATE = "    pub fn validate(&self) -> Result<(), ParliamentReducerErrorV1> {"
CAPACITY_REGISTRATION = "    fn record_hidden_sortition_capacity_failure("
ELECTION_REGISTRATION = "    pub(crate) fn register_sortition_request("
FAIL_ELECTION = "    pub fn fail_body_election_no_roster("
PLAN_DRIVER = "    pub fn plan_driver_v1("
CADENCE = "    pub(crate) fn parliament_sortition_pulse_epoch_length_v1("
CREATE_ATTEMPT = "    fn create_parliament_host_attempt("
BASELINE_EXECUTOR = "    impl Execute for gov::CreateParliamentGovernanceAttemptV1 {"
SORAFS_EXECUTOR = (
    "impl Execute for iroha_data_model::isi::sorafs_authority::"
    "CreateSorafsAuthorityParliamentAttemptV1 {"
)
BASELINE_DELEGATION = (
    "            create_parliament_host_attempt(\n"
    "                ParliamentProposalHost::Baseline(proposal_record),\n"
)
SORAFS_DELEGATION = "        create_parliament_host_attempt(host, self.attempt_sequence, tx)\n"
CREATION_BYPASS = (
    "    fn bypass(tx: &mut StateTransaction<'_, '_>) -> Result<(), Error> {\n"
    "        create_parliament_host_attempt(todo!(), 0, tx)\n    }\n\n"
)
CONFIRMATION_TEST = (
    "fn narrow_confirmation_request_freezes_exact_current_snapshot_and_schedule() {"
)
SCHEDULE_FLOOR = (
    "\n            || {0}sortition_pulse_epoch_length_blocks\n"
    "                < MIN_PARLIAMENT_SORTITION_PULSE_EPOCH_LENGTH_BLOCKS_V1\n"
)
CADENCE_CALL = (
    "        let sortition_pulse_epoch_length_blocks =\n"
    "            parliament_sortition_pulse_epoch_length_v1(state_transaction)?;\n"
)
PLANNER_WAIT_END = (
    "            }\n            // No committed pulse at the frozen slot: nothing is due, at any height."
)


def _slot_rule_sources() -> dict[str, str]:
    return {
        REDUCER_PATH: guard.read_rust_with_includes(REDUCER_PATH),
        PLANNER_PATH: guard.read(PLANNER_PATH),
        WORLD_PATH: guard.read(WORLD_PATH),
        WORLD_HOST_PATH: guard.read(WORLD_HOST_PATH),
    }


def _check_slot_rule(sources: dict[str, str]) -> None:
    guard.require_sortition_slot_rule(*(sources[path] for path in SLOT_RULE_PATHS))


def test_sortition_slot_rule_baseline_and_entrypoint() -> None:
    """The aligned slot rule, its frozen inputs and the absent substitution path are bound."""
    _check_slot_rule(_slot_rule_sources())
    assert _main_calls("require_sortition_slot_rule") == 1


@pytest.mark.parametrize("path,declaration,old,new", (
    # The pure alignment helper.
    (REDUCER_PATH, ALIGNED, "earliest.checked_add(lead)", "earliest.checked_add(0)"),
    (REDUCER_PATH, ALIGNED, "earliest.checked_add(lead)", "Some(earliest.saturating_add(lead))"),
    (REDUCER_PATH, ALIGNED,
     "epoch_length_blocks - 1 - earliest % epoch_length_blocks",
     "epoch_length_blocks - earliest % epoch_length_blocks"),
    (REDUCER_PATH, ALIGNED,
     "    if height.checked_add(1).is_none() {\n        return None;\n    }\n", ""),
    (REDUCER_PATH, ALIGNED, "earliest == 0 || ", ""),
    (REDUCER_PATH, ALIGNED,
     "epoch_length_blocks < MIN_PARLIAMENT_SORTITION_PULSE_EPOCH_LENGTH_BLOCKS_V1",
     "epoch_length_blocks == 0"),
    (REDUCER_PATH, "pub const MIN_PARLIAMENT_SORTITION_PULSE_EPOCH_LENGTH_BLOCKS_V1: u64",
     "", " = 1; const RETIRED_FLOOR: u64"),
    # The retired rule: slot = request_height + delay.
    (REDUCER_PATH, DERIVED,
     "aligned_sortition_pulse_height_v1(earliest, self.sortition_pulse_epoch_length_blocks)",
     "Some(earliest)"),
    (REDUCER_PATH, DERIVED,
     "aligned_sortition_pulse_height_v1(earliest, self.sortition_pulse_epoch_length_blocks)",
     "request_height.checked_add(self.sortition_pulse_delay_blocks)"),
    (REDUCER_PATH, DERIVED,
     "aligned_sortition_pulse_height_v1(earliest, self.sortition_pulse_epoch_length_blocks)",
     "aligned_sortition_pulse_height_v1(earliest, live_epoch_length_blocks())"),
    (REDUCER_PATH, DERIVED,
     "delayed.max(previous.checked_add(1)?)", "delayed.max(previous)"),
    (REDUCER_PATH, DERIVED, "Some(previous) => delayed.max(previous.checked_add(1)?),",
     "Some(_) => delayed,"),
    (REDUCER_PATH, DERIVED,
     "request_height.checked_add(self.sortition_pulse_delay_blocks)?",
     "request_height.saturating_add(self.sortition_pulse_delay_blocks)"),
    (REDUCER_PATH, NEXT_SLOT, "            .max();", "            .min();"),
    (REDUCER_PATH, NEXT_SLOT,
     "(slot.beacon_session_id == beacon_session_id).then_some(slot.height)", "None::<u64>"),
    (REDUCER_PATH, NEXT_SLOT,
     "self.derived_sortition_generation_pulse_height_v1(request_height, previous)",
     "self.derived_sortition_generation_pulse_height_v1(request_height, None)"),
    (REDUCER_PATH, ENSURE_SLOT, "!= Some(pulse_height)", "== None"),
    (REDUCER_PATH, ENSURE_SLOT,
     "core::cmp::Ordering::Equal if generation_request_height == request_height => {}",
     "core::cmp::Ordering::Equal => {}"),
    (REDUCER_PATH, ENSURE_SLOT,
     "core::cmp::Ordering::Equal | core::cmp::Ordering::Greater => {\n"
     "                    return Err(ParliamentReducerErrorV1::InvalidSortitionPulseSchedule);\n"
     "                }", "_ => {}"),
    # Both registration paths check the claimed slot.
    (REDUCER_PATH, CAPACITY_REGISTRATION,
     "self.ensure_sortition_generation_pulse_height_v1(", "self.unchecked_sortition_slot("),
    (REDUCER_PATH, ELECTION_REGISTRATION,
     "self.ensure_sortition_generation_pulse_height_v1(", "self.unchecked_sortition_slot("),
    (REDUCER_PATH, ELECTION_REGISTRATION,
     "            request.request_height,\n            request.pulse_height,\n"
     "            request.beacon_session_id,",
     "            request.request_height,\n            request.pulse_height,\n"
     "            other_session,"),
    (REDUCER_PATH, "    pub(crate) fn next_sortition_retry_v1(",
     "self.next_sortition_generation_pulse_height_v1(request_height, beacon_session_id)?",
     "request_height.checked_add(self.sortition_pulse_delay_blocks)?"),
    # The frozen field and its >= 3 validation, at construction and at restore.
    (REDUCER_PATH, "pub struct ParliamentAttemptStateV1 {",
     "    sortition_pulse_epoch_length_blocks: u64,\n", ""),
    (REDUCER_PATH, CONSTRUCTOR, SCHEDULE_FLOOR.format(""), "\n"),
    (REDUCER_PATH, CONSTRUCTOR, "sortition_pulse_delay_blocks == 0\n", "false\n"),
    (REDUCER_PATH, CONSTRUCTOR,
     "            sortition_pulse_epoch_length_blocks,\n            effect_preimage_hash,\n"
     "            expected_head,\n            required_bodies,\n            risk_locked: false,",
     "            sortition_pulse_epoch_length_blocks: 3,\n            effect_preimage_hash,\n"
     "            expected_head,\n            required_bodies,\n            risk_locked: false,"),
    (REDUCER_PATH, VALIDATE, SCHEDULE_FLOOR.format("self."), "\n"),
    (REDUCER_PATH, VALIDATE,
     "let invalid_sortition_generation_slots = self.invalid_sortition_generation_slots_v1();",
     "let invalid_sortition_generation_slots = BTreeSet::<ParliamentPulseSlotV1>::new();"),
    (REDUCER_PATH, VALIDATE,
     "                request.beacon_session_id,\n                request.pulse_height,\n"
     "            )) {\n                return Err(ParliamentReducerErrorV1::InvalidSortitionPulseSchedule);",
     "                request.beacon_session_id,\n                request.pulse_height,\n"
     "            )) {\n                return Ok(());"),
    (REDUCER_PATH, RECHECK, "                != Some(slot.height)", "                == None"),
    (REDUCER_PATH, RECHECK, "            previous = Some(*slot);\n", ""),
    (REDUCER_PATH, RECHECK,
     ".filter(|previous| previous.beacon_session_id == slot.beacon_session_id)", ""),
    # The retired substitution path: a pulse wait that can be failed.
    (REDUCER_PATH, FAIL_ELECTION,
     "        if election.attempt.status != BodyElectionAttemptStatusV1::AcceptingInvitations {",
     "        if election.attempt.status == BodyElectionAttemptStatusV1::AwaitingPulse {\n"
     "            return self.fail_election_missing_its_pulse(election_attempt_id, current_height);\n"
     "        }\n"
     "        if election.attempt.status != BodyElectionAttemptStatusV1::AcceptingInvitations {"),
    (REDUCER_PATH, FAIL_ELECTION,
     "        election_attempt_id: BodyElectionAttemptId,\n        current_height: u64,\n",
     "        election_attempt_id: BodyElectionAttemptId,\n        pulse_known: bool,\n"
     "        current_height: u64,\n"),
    (REDUCER_PATH, FAIL_ELECTION,
     "BodyElectionAttemptStatusV1::AcceptingInvitations {",
     "BodyElectionAttemptStatusV1::AcceptingInvitations\n"
     "            && election.attempt.status != BodyElectionAttemptStatusV1::AwaitingPulse\n        {"),
    (REDUCER_PATH, FAIL_ELECTION,
     "            .is_none_or(|close_height| current_height <= close_height)",
     "            .is_some_and(|close_height| current_height <= close_height)"),
    (REDUCER_PATH, FAIL_ELECTION,
     "            return Err(ParliamentReducerErrorV1::InvalidRoster);",
     "            ParliamentElectionFailureKindV1::EmptyAcceptedRoster"),
    (REDUCER_PATH, "pub enum ParliamentElectionFailureKindV1 {",
     "    EmptyAcceptedRoster,\n", "    MissingPulse,\n    EmptyAcceptedRoster,\n"),
    (REDUCER_PATH, VALIDATE,
     "                        || election.failure_kind.is_some()\n"
     "                        || election.failure_height.is_some()\n"
     "                    {\n"
     "                        return Err(ParliamentReducerErrorV1::ImmutableBindingMismatch);",
     "                    {\n"
     "                        return Err(ParliamentReducerErrorV1::ImmutableBindingMismatch);"),
    (REDUCER_PATH, VALIDATE,
     "let drawn_empty_terminal = election.pulse_id.is_some()\n",
     "let drawn_empty_terminal = true\n"),
    # The planner proposes nothing for a wait without its exact pulse.
    (PLANNER_PATH, PLAN_DRIVER, PLANNER_WAIT_END,
     "            } else if pulse_height < committed_height {\n"
     "                for (election_id, _) in elections {\n"
     "                    try_due(\n                        &mut state,\n                        due,\n"
     "                        ParliamentLifecycleTransitionV1::FailBodyElectionNoRoster(\n"
     "                            ParliamentFailBodyElectionNoRosterV1 {\n"
     "                                election_attempt_id: election_id,\n"
     "                            },\n                        ),\n"
     "                        |state| state.fail_body_election_no_roster(id, election_id, height),\n"
     "                    );\n                }\n"
     + PLANNER_WAIT_END),
    (PLANNER_PATH, PLAN_DRIVER,
     "world.verified_pulse(session, pulse_height)",
     "world.verified_pulse(session, pulse_height).or_else(|| world.verified_pulse(session, height))"),
    (PLANNER_PATH, PLAN_DRIVER,
     "                && request.pulse_height <= committed_height\n", ""),
    (PLANNER_PATH, PLAN_DRIVER, "            if !sealed {\n", "            {\n"),
    (PLANNER_PATH, PLAN_DRIVER,
     "                election.attempt.status == BodyElectionAttemptStatusV1::AcceptingInvitations\n",
     "                election.attempt.status != BodyElectionAttemptStatusV1::Drawing\n"),
    # The executor freezes the NPoS epoch length from committed state, or creates nothing.
    (WORLD_PATH, CADENCE,
     "epoch.mode != iroha_data_model::parameter::system::ConsensusMode::Npos\n            || ", ""),
    (WORLD_PATH, CADENCE,
     "\n            || epoch.authorization.last_height % epoch_length_blocks != 0", ""),
    (WORLD_PATH, CADENCE, ".ok_or_else(no_native_cadence)?;", ".unwrap_or(3);"),
    (WORLD_PATH, CADENCE,
     "state_transaction.world.sumeragi_npos_parameters()",
     "state_transaction.world.sumeragi_parameters()"),
    (WORLD_PATH, CADENCE, ".map_err(|_| no_native_cadence())?\n", ".unwrap()\n"),
    (WORLD_PATH, CADENCE,
     "PARLIAMENT_SORTITION_REQUIRES_NPOS_CADENCE_V1.into(),", "String::new().into(),"),
    (WORLD_PATH, CADENCE, "            return Err(no_native_cadence());", "            {}"),
    (WORLD_PATH, CREATE_ATTEMPT, CADENCE_CALL,
     "        let sortition_pulse_epoch_length_blocks = 3;\n"),
    (WORLD_PATH, CREATE_ATTEMPT, CADENCE_CALL,
     "        let sortition_pulse_epoch_length_blocks = state_transaction\n"
     "            .gov\n            .parliament_sortition_pulse_epoch_length_blocks;\n"),
    # A write before the cadence rejection, including the proposal host's own writer.
    (WORLD_PATH, CREATE_ATTEMPT, CADENCE_CALL,
     "        state_transaction\n            .world\n"
     "            .put_governance_proposal(proposal_id, proposal_record.clone())\n"
     "            .map_err(governance_proposal_storage_error)?;\n" + CADENCE_CALL),
    (WORLD_PATH, CREATE_ATTEMPT, CADENCE_CALL,
     "        state_transaction.world.parliament_attempt_counts.get_mut();\n" + CADENCE_CALL),
    (WORLD_PATH, CREATE_ATTEMPT, CADENCE_CALL,
     "        host.clone().write_status(\n"
     "            crate::state::GovernanceProposalStatus::Proposed,\n"
     "            state_transaction,\n        )?;\n" + CADENCE_CALL),
    (WORLD_PATH, CREATE_ATTEMPT,
     ".parliament_sortition_pulse_delay_blocks, sortition_pulse_epoch_length_blocks),",
     ".parliament_sortition_pulse_delay_blocks, 3),"),
    # The created attempt keeps its canonical content-derived identity.
    (WORLD_PATH, CREATE_ATTEMPT, "id: governance_attempt_id,", "id: foreign_attempt_id,"),
    (WORLD_PATH, CREATE_ATTEMPT, "ProposalContentId::new(host.fingerprint())",
     "ProposalContentId::new([0; 32])"),
    # Both executors only read, then end by delegating to the one creation function.
    (WORLD_PATH, BASELINE_EXECUTOR, BASELINE_DELEGATION,
     "            state_transaction\n                .world\n"
     "                .put_governance_proposal(proposal_id, proposal_record.clone())\n"
     "                .map_err(governance_proposal_storage_error)?;\n" + BASELINE_DELEGATION),
    (WORLD_PATH, BASELINE_EXECUTOR, BASELINE_DELEGATION,
     "            create_unchecked_attempt(\n"
     "                ParliamentProposalHost::Baseline(proposal_record),\n"),
    (WORLD_HOST_PATH, SORAFS_EXECUTOR, SORAFS_DELEGATION,
     "        tx.world.sorafs_authority_proposals.remove(&self.proposal.fingerprint());\n"
     + SORAFS_DELEGATION),
    (WORLD_HOST_PATH, SORAFS_EXECUTOR, SORAFS_DELEGATION,
     "        create_unchecked_attempt(host, self.attempt_sequence, tx)\n"),
    # Attempt creation keeps its closed caller set.
    (WORLD_PATH, BASELINE_EXECUTOR, BASELINE_EXECUTOR, CREATION_BYPASS + BASELINE_EXECUTOR),
    (WORLD_HOST_PATH, SORAFS_EXECUTOR, SORAFS_EXECUTOR, CREATION_BYPASS + SORAFS_EXECUTOR),
    # Both frozen schedule inputs are `u64`: a swapped tuple still compiles.
    (WORLD_PATH, CREATE_ATTEMPT,
     "(state_transaction\n                    .gov\n"
     "                    .parliament_sortition_pulse_delay_blocks, sortition_pulse_epoch_length_blocks),",
     "(sortition_pulse_epoch_length_blocks, state_transaction\n                    .gov\n"
     "                    .parliament_sortition_pulse_delay_blocks),"),
    (REDUCER_PATH, "    pub fn try_new(",
     "                sortition_pulse_delay_blocks,\n                sortition_pulse_epoch_length_blocks,\n"
     "            ),",
     "                sortition_pulse_epoch_length_blocks,\n                sortition_pulse_delay_blocks,\n"
     "            ),"),
    (REDUCER_PATH, CONSTRUCTOR,
     "(sortition_pulse_delay_blocks, sortition_pulse_epoch_length_blocks): (u64, u64),",
     "(sortition_pulse_epoch_length_blocks, sortition_pulse_delay_blocks): (u64, u64),"),
    (WORLD_PATH, "    fn canonical_confirmation_sortition_request_v1(",
     ".next_sortition_generation_pulse_height_v1(request_height, beacon_session_id)",
     ".sortition_pulse_delay_blocks().checked_add(request_height)"),
    (WORLD_PATH, "gov::ParliamentLifecycleTransitionV1::FailBodyElectionNoRoster(payload) => {",
     "                            payload.election_attempt_id,\n",
     "                            payload.election_attempt_id,\n"
     "                            pulse_known,\n"),
    (WORLD_PATH, CONFIRMATION_TEST, "            assert_eq!(request.pulse_height, 13);\n", ""),
    (WORLD_PATH, CONFIRMATION_TEST,
     "(request.pulse_height + 1) % attempt.sortition_pulse_epoch_length_blocks(),",
     "request.pulse_height % attempt.sortition_pulse_epoch_length_blocks(),"),
    (WORLD_PATH, CONFIRMATION_TEST,
     "request.pulse_height >= request_height + attempt.sortition_pulse_delay_blocks()",
     "request.pulse_height == request_height + attempt.sortition_pulse_delay_blocks()"),
))
def test_sortition_slot_rule_rejects_the_retired_rule_and_substitution_path(
    path: str, declaration: str, old: str, new: str,
) -> None:
    """Reverting the slot rule, its frozen inputs or the exact wait is refused at its owner."""
    sources = _slot_rule_sources()
    if declaration.endswith("=> {"):
        body = guard.section(
            sources[path], declaration,
            "gov::ParliamentLifecycleTransitionV1::SealBodyRoster(payload) => {", path,
        )
    elif not old:
        body = declaration
        old = declaration
        new = declaration + new
    else:
        body = guard.rust_item(sources[path], declaration, path)
    assert body.count(old) == 1, (declaration, old)
    sources[path] = sources[path].replace(body, body.replace(old, new, 1), 1)
    sources[path] += "\n/* " + old + " */\n"
    with pytest.raises(RuntimeError, match=re.escape(path)):
        _check_slot_rule(sources)


@pytest.mark.parametrize("path", SLOT_RULE_PATHS)
@pytest.mark.parametrize("identifier", guard.RETIRED_SORTITION_SUBSTITUTION_IDENTIFIERS)
def test_sortition_slot_rule_rejects_each_retired_identifier(path: str, identifier: str) -> None:
    """Every retired missing-pulse name is refused in code and accepted in comments."""
    sources = _slot_rule_sources()
    sources[path] += f"\n// {identifier} is retired.\nconst RETIRED_NOTE: &str = \"{identifier}\";\n"
    _check_slot_rule(sources)
    sources[path] += f"\n#[cfg(test)]\nmod reintroduced {{\n    fn probe() {{ let _ = {identifier}; }}\n}}\n"
    with pytest.raises(RuntimeError, match="retired missing-pulse substitution path returned"):
        _check_slot_rule(sources)


def test_substitution_path_scan_keeps_the_timed_ovn_ballot_names() -> None:
    """Whole identifiers are compared: the ballot's release-pulse names stay legal."""
    live = (
        "fn ballot() {\n    let release_pulse_available = true;\n"
        "    let _ = ParliamentBallotFailureKindV1::ReleasePulseUnavailable;\n"
        "    let _ = attempt.unavailable_release_pulse_slots_v1();\n"
        "    let _ = attempt.classifies_release_pulse_unavailable_at(slot);\n"
        "    let _ = parliament_verified_pulse_available_v1(world);\n}\n"
    )
    guard.require_substitution_path_absent("x.rs", live)
    with pytest.raises(RuntimeError, match="'PulseUnavailable', 'pulse_available'"):
        guard.require_substitution_path_absent(
            "x.rs", live + "fn f(pulse_available: bool) { E::PulseUnavailable; }\n"
        )


@pytest.mark.parametrize("path,declaration,anchor,replacement", (
    (REDUCER_PATH, ALIGNED, "    Some(height)\n",
     "    // Never saturating: earliest.saturating_add(lead) is not used.\n    Some( height )\n"),
    (REDUCER_PATH, DERIVED, "            None => delayed,\n",
     "            /* request_height + delay was the retired slot */\n            None =>\n"
     "                delayed,\n"),
    (REDUCER_PATH, FAIL_ELECTION,
     "        election.failure_height = Some(current_height);\n",
     "        // An AwaitingPulse election never reaches this line.\n"
     "        election.failure_height =\n            Some(current_height);\n"),
    (PLANNER_PATH, PLAN_DRIVER, PLANNER_WAIT_END,
     "            }\n            // FailBodyElectionNoRoster is never proposed for a wait."),
    (WORLD_PATH, CADENCE, "        Ok(epoch_length_blocks)\n",
     "        // Node-local configuration is never read here.\n        Ok( epoch_length_blocks )\n"),
    (WORLD_PATH, CREATE_ATTEMPT, CADENCE_CALL,
     "            // .put_parliament_attempt(attempt) comes later.\n" + CADENCE_CALL),
))
def test_sortition_slot_rule_accepts_comment_and_layout_changes(
    path: str, declaration: str, anchor: str, replacement: str,
) -> None:
    """Comments and whitespace neither restore the retired rule nor lose a pin."""
    sources = _slot_rule_sources()
    body = guard.rust_item(sources[path], declaration, path)
    assert body.count(anchor) == 1
    sources[path] = sources[path].replace(body, body.replace(anchor, replacement, 1), 1)
    _check_slot_rule(sources)


RESTORE_PATH = guard.RESTORE_TESTS_PATH
MODEL_PATH = "formal/sora_parliament/SoraParliamentV1.tla"
MODEL_CONFIG_PATH = "formal/sora_parliament/SoraParliamentV1.cfg"
PULSE_APPEND_REUSE = (
    "        if self.global_beacon_pulse_slots.get(&pulse_slot).is_some() {\n"
    "            return Err(GlobalThresholdBeaconError::ReusedPulse);\n        }\n"
)
RELEASE_GUARD = (
    "            .unavailable_release_pulse_slots_v1()\n            .iter()\n"
    "            .any(|slot| self.global_beacon_pulse_slots.get(slot).is_some())"
)
RESTORE_SLOT_CHECK = "        if pulse_slots.get(&(logical_session, pulse.height)) != Some(pulse_id) {"
RESTORE_KEY_SESSION = (
    "        let key_session = key_sessions.get(&pulse.session_id).ok_or_else(|| {\n"
)
FRESH_SLOT = "    /\\ sortitionPulseHeight' = FreshSortitionPulseSlot\n"


@pytest.mark.parametrize("path,old,new,message", (
    # No Parliament-derived state vetoes or contradicts a consensus pulse.
    (STATE_PATH, PULSE_APPEND_REUSE,
     PULSE_APPEND_REUSE
     + "        if self.parliament_required_beacon_pulse_slots.get(&pulse_slot).is_some() {\n"
     "            return Err(GlobalThresholdBeaconError::InvalidPulseHistory);\n        }\n",
     "must not read governance state"),
    (STATE_PATH, PULSE_APPEND_REUSE,
     "        if self.global_beacon_pulse_slots.get(&pulse_slot).is_some() {\n"
     "            return Err(GlobalThresholdBeaconError::PersistenceConflict);\n        }\n",
     "verify_and_advance_global_beacon_pulse"),
    (STATE_PATH, PULSE_APPEND_REUSE, "", "verify_and_advance_global_beacon_pulse"),
    # The retired sortition half of the attempt-write veto.
    (STATE_PATH, RELEASE_GUARD,
     RELEASE_GUARD.replace("unavailable_release_pulse_slots_v1", "required_beacon_pulse_slots_v1"),
     "ballot-only release-slot guard"),
    (STATE_PATH, RELEASE_GUARD,
     RELEASE_GUARD + "\n            || attempt\n                .required_beacon_pulse_slots_v1()\n"
     "                .iter()\n"
     "                .any(|slot| self.global_beacon_pulse_slots.get(slot).is_some())",
     "ballot-only release-slot guard"),
    (STATE_PATH, "impl World {",
     "fn retired(world: &World) -> usize {\n"
     "    world.parliament_unavailable_beacon_pulse_slots.view().len()\n}\nimpl World {",
     "retired missing-pulse substitution path returned"),
    (STATE_PATH, "            parliament_derived_read_indexes_v1(attempts.iter(), |content| {\n",
     "            parliament_derived_read_indexes_v1(attempts.iter(), |content| {\n"
     "                self.global_beacon_pulse_slots.view().iter().next().is_none() ||\n",
     "rebuild_governance_read_indexes must contain"),
    # The predecessor indexes take closure receipts from the predecessor table.
    (STATE_PATH, "                    reverted_hosted\n", "                    hosted\n",
     "rebuild_governance_read_indexes must contain"),
    (STATE_PATH,
     "    is_closed: impl Fn(ProposalContentId) -> bool,\n"
     ") -> Result<ParliamentDerivedReadIndexesV1, String> {",
     "    is_closed: impl Fn(ProposalContentId) -> bool,\n"
     "    finalized_beacon_pulse_slots: &BTreeSet<(BeaconSessionId, u64)>,\n"
     ") -> Result<ParliamentDerivedReadIndexesV1, String> {",
     "must be rebuilt from attempts and closure receipts alone"),
    # Pulse demand is every open attempt's frozen slots, never filtered by a stored pulse.
    (STATE_PATH,
     "            .into_iter()\n            .filter(|_| !is_closed(attempt.proposal_content_id()))\n",
     "            .into_iter()\n",
     "pulse demand must be every open attempt's frozen slots"),
    (STATE_PATH,
     "            .required_beacon_pulse_slots_v1()\n            .into_iter()\n",
     "            .required_beacon_pulse_slots_v1()\n            .into_iter()\n"
     "            .filter(|slot| !stored_pulses.contains(slot))\n",
     "pulse demand must be every open attempt's frozen slots"),
    # Restore never reports a stored pulse as conflicting with governance state.
    (RESTORE_PATH, RESTORE_SLOT_CHECK,
     "        let _waits = world.parliament_attempts.view();\n" + RESTORE_SLOT_CHECK,
     "must not read governance state"),
    (RESTORE_PATH, RESTORE_KEY_SESSION,
     "        if unavailable_beacon_pulse_slots.contains(&(logical_session, pulse.height)) {\n"
     "            return Err(invalid_global_beacon_persistence(\"conflict\"));\n        }\n"
     + RESTORE_KEY_SESSION,
     "retired missing-pulse substitution path returned"),
    (RESTORE_PATH, RESTORE_KEY_SESSION,
     "        if stale.contains(&(logical_session, pulse.height)) {\n"
     "            return Err(invalid_global_beacon_persistence(\n"
     "                \"finalized pulse conflicts with a Parliament slot terminally classified as unavailable\",\n"
     "            ));\n        }\n" + RESTORE_KEY_SESSION,
     "restore conflict returned"),
    # A governance read anywhere in the node driver.
    (LANE_EXECUTOR_PATH, "", GOVERNANCE_READ, "must not read governance state"),
    # The model: every slot is the derived native slot and no missing-pulse terminal exists.
    (MODEL_PATH, FRESH_SLOT,
     "    /\\ sortitionPulseHeight' = height + SortitionPulseDelayBlocks\n",
     "retired missing-pulse or unaligned-slot model returned"),
    (MODEL_PATH, FRESH_SLOT, "    /\\ sortitionPulseHeight' = height + 1\n",
     "every modeled sortition slot must be the derived native pulse slot"),
    (MODEL_PATH, "    /\\ confirmationPulseHeight' = FreshSortitionPulseSlot\n",
     "    /\\ confirmationPulseHeight' = policyResultHeight\n",
     "missing modeled source binding"),
    (MODEL_PATH, "", "\nFailSortitionPulseUnavailable ==\n    FALSE\n",
     "retired missing-pulse or unaligned-slot model returned"),
    (MODEL_PATH, 'SortitionFailureKinds == {None, "HiddenElectorateCapacityUnavailable"}',
     'SortitionFailureKinds ==\n    {None, "HiddenElectorateCapacityUnavailable", "PulseUnavailable"}',
     "missing modeled source binding"),
    (MODEL_PATH, "       /\\ EpochLengthBlocks >= 3\n", "       /\\ EpochLengthBlocks >= 1\n",
     "missing modeled source binding"),
    (MODEL_PATH, "IsNativePulseHeight(candidate) == (candidate + 1) % EpochLengthBlocks = 0",
     "IsNativePulseHeight(candidate) == candidate % EpochLengthBlocks = 0",
     "missing modeled source binding"),
    (MODEL_PATH, "            ELSE MaxHeightOf(priorSlots) + 1\n",
     "            ELSE MaxHeightOf(priorSlots)\n", "missing modeled source binding"),
    (MODEL_PATH, "    SortitionPulseSlot(height, PriorSortitionGenerationSlots)\n",
     "    SortitionPulseSlot(height, {})\n", "missing modeled source binding"),
    (MODEL_PATH, "\nAwaitingPulseLeavesOnlyByExactConsumption ==",
     "\nAwaitingPulseMayLeaveOtherwise ==", "missing modeled source binding"),
    (MODEL_PATH, "\nExactPulseWaitIsGovernanceLocal ==",
     "\nExactPulseWaitIsGovernanceLocal ==\n    TRUE\nRetiredExactPulseWait ==",
     "missing modeled source binding"),
    (MODEL_PATH, "        /\\ ~sortitionPulseKnown => ~ENABLED ConsumeInitialSortitionBatch\n\n",
     "\n", "missing modeled source binding"),
    (MODEL_PATH, "        /\\ ~ENABLED RetryInitialSortitionBatch\n        /\\ \\A candidateCount",
     "        /\\ \\A candidateCount", "missing modeled source binding"),
    (MODEL_PATH, "\nNativeSortitionPulseSlots ==",
     "\nNativeSortitionPulseSlots == TRUE\nNativeSortitionPulseSlots ==",
     "must be declared exactly once"),
    (MODEL_PATH, "\nSortitionSlotNeverChangesAfterRegistration ==",
     "\nSortitionSlotNeverChangesAfterRegistration == TRUE\n"
     "SortitionSlotNeverChangesAfterRegistration ==",
     "must be declared exactly once"),
    (MODEL_CONFIG_PATH, "    EpochLengthBlocks = 3\n", "    EpochLengthBlocks = 5\n",
     "the modeled epoch length must be bound exactly once"),
    (MODEL_CONFIG_PATH, "    EpochLengthBlocks = 3\n", "    EpochLengthBlocks = 30\n",
     "the modeled epoch length must be bound exactly once"),
    (MODEL_CONFIG_PATH, "    EpochLengthBlocks = 3\n", "    EpochLengthBlocks = 3 + 1\n",
     "the modeled epoch length must be bound exactly once"),
    (MODEL_CONFIG_PATH, "    EpochLengthBlocks = 3\n",
     "    EpochLengthBlocks = 3\n    EpochLengthBlocks = 3\n", "the modeled epoch length must be bound exactly once"),
    (MODEL_CONFIG_PATH, "    EpochLengthBlocks = 3\n", "    \\* EpochLengthBlocks = 3\n",
     "the modeled epoch length must be bound exactly once"),
    (MODEL_CONFIG_PATH, "    EpochLengthBlocks = 3\n", "", "the modeled epoch length must be bound exactly once"),
    (MODEL_CONFIG_PATH, "    AwaitingPulseLeavesOnlyByExactConsumption\n", "",
     "property block mismatch"),
    (MODEL_CONFIG_PATH, "    SortitionSlotNeverChangesAfterRegistration\n", "",
     "property block mismatch"),
    (MODEL_CONFIG_PATH,
     "    AwaitingPulseLeavesOnlyByExactConsumption\n    SortitionSlotNeverChangesAfterRegistration\n",
     "    SortitionSlotNeverChangesAfterRegistration\n    AwaitingPulseLeavesOnlyByExactConsumption\n",
     "property block mismatch"),
    (MODEL_CONFIG_PATH, "\nPROPERTIES\n", "\n\\* PROPERTIES\n", "cannot locate section"),
    (MODEL_CONFIG_PATH, "    NativeSortitionPulseSlots\n", "", "invariant block mismatch"),
    (MODEL_CONFIG_PATH, "    StrictlyIncreasingGenerationSlots\n", "", "invariant block mismatch"),
    (MODEL_CONFIG_PATH, "    FrozenSortitionRequestSlot\n", "", "invariant block mismatch"),
    (MODEL_CONFIG_PATH, "    ExactPulseWaitIsGovernanceLocal\n", "", "invariant block mismatch"),
    (MODEL_CONFIG_PATH,
     "    NativeSortitionPulseSlots\n    StrictlyIncreasingGenerationSlots\n",
     "    StrictlyIncreasingGenerationSlots\n    NativeSortitionPulseSlots\n",
     "invariant block mismatch"),
))
def test_production_checker_enforces_pulse_isolation_state_and_model_pins(
    path: str, old: str, new: str, message: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Negative source mutations of the pins bound inside the production entrypoint."""
    original_read = guard.read
    source = original_read(path)
    if old:
        assert source.count(old) >= 1, old
        mutated = source.replace(old, new, 1)
    else:
        mutated = source + new
    assert mutated != source
    monkeypatch.setattr(
        guard, "read", lambda relative: mutated if relative == path else original_read(relative)
    )
    with pytest.raises(RuntimeError, match=message):
        guard.main()


KURA_RETAINED_PATH = "crates/iroha_core/src/kura/publication_lease/retained.rs"
KEYED_RETIREMENT = """            let publication = self.publication.as_mut().expect("publication");
            let retired = publication.retired_keyed.take();
            if publication.published
                && let Some((previous, Some(tip))) = retired
            {
                // A fixed-size notice only, outside all State and lifecycle writers.
                // Proof construction and disk I/O belong to the local worker.
                previous.notify_session_export(tip);
            }
"""
CHECKPOINT_PUBLISH = '            if self\n                .publication\n                .as_ref()\n                .is_some_and(|publication| publication.published)\n                && let Some(checkpoint) = self\n                    .publication\n                    .as_mut()\n                    .expect("publication")\n                    .runtime_checkpoint\n                    .take()\n            {\n                checkpoint.publish();\n            }\n'
TERMINAL_RELEASE = (
    "        if terminal {\n            mv::BlockRetirement::release_writers(self);\n"
    + CHECKPOINT_PUBLISH
    + "            // Releasing persistent nodes can wake allocation waiters. All publication\n"
    "            // fences and physical writers must be free before dropping retired versions.\n"
    + KEYED_RETIREMENT + "        }\n"
)
TERMINAL_NOTICES = (
    "        // Every attempt scope has ended; reversible fields recovered above and\n"
    "        // terminal fields retired here before any original Kura release callback.\n"
    "        self.publication\n            .as_mut()\n"
    "            .expect(\"retained original publication\")\n"
    "            .geometry_cleanup\n            .retire_notices();\n"
)
KURA_CALLBACK_TESTS_PATH = "crates/iroha_core/src/state/publication_effect_kura_tests.rs"
KURA_LEASE_PATH = "crates/iroha_core/src/kura/publication_lease.rs"
KURA_RAW_CLAIM_PATH = "crates/iroha_core/src/kura/lane_geometry/raw_attempt.rs"


def test_kura_claim_cleanup_current_owner_baseline_and_connection() -> None:
    """The current wrapper/claim check is invoked by retained publication checking."""
    guard.require_kura_claim_cleanup(*(guard.read(path) for path in
        (KURA_LEASE_PATH, KURA_RAW_CLAIM_PATH, KURA_RETAINED_PATH)))
    guard.require_publication_kura_cleanup(guard.read(PUBLICATION_PATH))
    body = ast.parse(inspect.getsource(guard.require_publication_kura_cleanup))
    calls = [node for node in ast.walk(body) if isinstance(node, ast.Call)
             and isinstance(node.func, ast.Name) and node.func.id == "require_kura_claim_cleanup"]
    assert len(calls) == 1 and len(calls[0].args) == 3
    assert ast.literal_eval(calls[0].args[0].args[0]) == KURA_LEASE_PATH
    assert ast.literal_eval(calls[0].args[1].args[0]) == KURA_RAW_CLAIM_PATH
    assert calls[0].args[2].id == "retained"


@pytest.mark.parametrize("path,declaration,wrapper", (
    (KURA_LEASE_PATH, "impl KuraPublicationReleases", "#[cfg(any())] {item}"),
    (KURA_LEASE_PATH, "impl KuraPublicationReleases", "mod other {{ {item} }}"),
    (KURA_RAW_CLAIM_PATH, "impl RawGeometryReleases", "unused! {{ {item} }}"),
    (KURA_RAW_CLAIM_PATH, "pub(in crate::kura) fn end_publication(", "impl OtherGate {{ {item} }}"),
    (KURA_RAW_CLAIM_PATH, "fn release(&self, abandoned: bool)", "#[cfg(any())] impl RawGeometryClaim {{ {item} }}"),
    (KURA_RETAINED_PATH, "fn release_into(", "#[cfg(any())] impl AcquiredKuraPublicationFences<'_> {{ {item} }}"),
    (KURA_RETAINED_PATH, "pub(crate) fn retire_notices(", "impl<'kura> OtherSlot<'kura> {{ {item} }}"),
))
def test_kura_claim_cleanup_rejects_enclosing_owner_decoys(
    path: str, declaration: str, wrapper: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Intact bodies cannot move into conditional, foreign, nested or macro owners."""
    original_read = guard.read
    source = original_read(path)
    item = guard.rust_item(source, declaration, path)
    changed = source.replace(item, "", 1) + "\n" + wrapper.format(item="    " + item)
    monkeypatch.setattr(guard, "read", lambda requested: changed if requested == path else original_read(requested))
    with pytest.raises(RuntimeError, match="unconditional"):
        guard.require_publication_kura_cleanup(original_read(PUBLICATION_PATH))


@pytest.mark.parametrize("gap", (" /* live method */ ", "\n", "\t"))
def test_kura_claim_cleanup_live_noop_cannot_hide_behind_disabled_copy(
    gap: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """The queue counterexample is also rejected at the actual Kura cleanup owner."""
    original_read = guard.read
    source = original_read(KURA_RETAINED_PATH)
    item = guard.rust_item(source, "fn release_into(", KURA_RETAINED_PATH)
    changed = (item[:item.index("{")] + "{}").replace("release_into(", "release_into" + gap + "(", 1)
    source = source.replace(item, changed, 1)
    source += "\n#[cfg(any())] impl AcquiredKuraPublicationFences<'_> {\n    " + item + "\n}\n"
    monkeypatch.setattr(guard, "read", lambda requested: source if requested == KURA_RETAINED_PATH else original_read(requested))
    with pytest.raises(RuntimeError, match="one live declaration token owner"):
        guard.require_publication_kura_cleanup(original_read(PUBLICATION_PATH))


@pytest.mark.parametrize("path,declaration,original,replacement", (
    (PUBLICATION_PATH, None,
     "geometry_cleanup: crate::kura::KuraPublicationSlot::new(&state.kura),",
     "geometry_cleanup: crate::kura::KuraPublicationSlot::new(&other.kura),"),
    (PUBLICATION_PATH, None,
     "    geometry_cleanup: crate::kura::KuraPublicationSlot<'state>,",
     "    unrelated_cleanup: crate::kura::KuraPublicationSlot<'state>,"),
    (PUBLICATION_PATH, None,
     "let mut geometry_lease = geometry_cleanup.physical_scope();",
     "let mut geometry_lease = other_cleanup.physical_scope();"),
    (PUBLICATION_PATH, None,
     "let mut geometry_lease = geometry_cleanup.physical_scope();\n"
     "        let mut effect_locks = effect_cleanup.physical_scope();",
     "let mut effect_locks = effect_cleanup.physical_scope();\n"
     "        let mut geometry_lease = geometry_cleanup.physical_scope();"),
    (PUBLICATION_PATH, None, "if prepared_geometry.is_some() {", "if true {"),
    (PUBLICATION_PATH, "        if prepared_geometry.is_some() {",
     "            })?;", "            }).unwrap();"),
    (PUBLICATION_PATH, "        if prepared_geometry.is_some() {",
     "TransactionsBlockError::PublicationBusy(wait)",
     "TransactionsBlockError::SnapshotObservationChanged"),
    (PUBLICATION_PATH, None,
     "effect_locks\n                .try_prepare()\n"
     "                .map_err(|(_, wait)| TransactionsBlockError::PublicationBusy(wait))?;",
     "effect_locks.prepare_blocking();"),
    (PUBLICATION_PATH, None,
     ".map_err(|(_, wait)| TransactionsBlockError::PublicationBusy(wait))?;",
     ".map_err(|(_, wait)| TransactionsBlockError::PublicationBusy(wait)).unwrap();"),
    (PUBLICATION_PATH, None,
     "            effect_locks\n                .try_prepare()",
     "            *irreversible = true;\n            effect_locks\n                .try_prepare()"),
    (PUBLICATION_PATH, None, "geometry.apply(geometry_lease.lease())", "geometry.apply(other_lease)"),
    (PUBLICATION_PATH, None, "        effect_locks.release_writers();", ""),
    (PUBLICATION_PATH, None, "        drop(geometry_lease);", ""),
    (PUBLICATION_PATH, "    fn attempt_original_publication(",
     "        drop(geometry_lease);", "        geometry_cleanup.retire_notices();\n        drop(geometry_lease);"),
    (PUBLICATION_PATH, "            Err(payload) => {",
     "                mv::BlockRetirement::release_writers(self);", ""),
    (PUBLICATION_PATH, "            Err(payload) => {",
     ".geometry_cleanup\n                    .retire_notices();", ".geometry_cleanup.release_writers();"),
    (PUBLICATION_PATH, "    pub(crate) fn try_publish_with_queue_fees(",
     "        let terminal = original.poisoned || original.published;",
     "        original.geometry_cleanup.retire_notices();\n"
     "        let terminal = original.poisoned || original.published;"),
    (PUBLICATION_PATH, "    pub(crate) fn try_publish_with_queue_fees(",
     "            .geometry_cleanup\n            .retire_notices();",
     "            .geometry_cleanup.release_writers();"),
    (PUBLICATION_PATH, "    pub(crate) fn try_publish_with_queue_fees(",
     "if matches!(result, StatePublicationOutcome::Published) {", "if terminal {"),
    (PUBLICATION_PATH, "    pub(crate) fn try_publish_with_queue_fees(",
     "self.state_ref.transactions.schedule_history_merge();", ""),
    (PUBLICATION_PATH, "    pub(crate) fn try_publish_with_queue_fees(", TERMINAL_NOTICES,
     "        self.state_ref.transactions.schedule_history_merge();\n" + TERMINAL_NOTICES),
    (PUBLICATION_PATH, "    pub(crate) fn try_publish_with_queue_fees(",
     "        result\n    }", "        StatePublicationOutcome::Published\n    }"),
    # Each mutation isolates retirement from the unchanged runtime checkpoint.
    (PUBLICATION_PATH, "    pub(crate) fn try_publish_with_queue_fees(", TERMINAL_RELEASE,
     "        if terminal {\n" + KEYED_RETIREMENT
     + "            mv::BlockRetirement::release_writers(self);\n" + CHECKPOINT_PUBLISH + "        }\n"),
    (PUBLICATION_PATH, "    pub(crate) fn try_publish_with_queue_fees(", KEYED_RETIREMENT, ""),
    (PUBLICATION_PATH, "    pub(crate) fn try_publish_with_queue_fees(", TERMINAL_RELEASE + TERMINAL_NOTICES,
     TERMINAL_RELEASE.replace(KEYED_RETIREMENT, "") + TERMINAL_NOTICES + KEYED_RETIREMENT),
    (PUBLICATION_PATH, "    pub(crate) fn try_publish_with_queue_fees(",
     "if publication.published", "if true"),
    (PUBLICATION_PATH, "    pub(crate) fn try_publish_with_queue_fees(",
     "previous.notify_session_export(tip);", ""),
    (PUBLICATION_PATH, "    pub(crate) fn try_publish_with_queue_fees(",
     "let terminal = original.poisoned", "previous.notify_session_export(tip); let terminal = original.poisoned"),
    (KURA_RETAINED_PATH, "impl Drop for Acquisition<'_, '_>",
     "self.fences.release_into(self.releases);", "drop(&mut self.fences);"),
    (KURA_RETAINED_PATH, "impl Drop for KuraPhysicalScope<'_, '_>",
     "self.0.release_writers();", "self.0.release_writers(); self.0.retire_notices();"),
    (KURA_RETAINED_PATH, "    fn release_into(",
     "guard.try_release_into(batch).is_ok()", "guard.try_release_into(other_batch).is_ok()"),
    (KURA_RETAINED_PATH, "    fn release_into(",
     'if cfg!(all(test, sumeragi_core_mutation = "HC274")) {', 'if true {'),
    (KURA_RETAINED_PATH, "    pub(crate) fn try_prepare(",
     "releases: &mut self.releases,", "releases: &mut other_releases,"),
    (KURA_RETAINED_PATH, "    pub(crate) fn try_prepare(",
     ".prepare_publication_fences(&mut acquisition.fences)?;",
     ".prepare_publication_fences(&mut acquisition.fences).unwrap();"),
    (KURA_RETAINED_PATH, "    fn release_writers(",
     "lease.fences.release_into(&mut self.releases);", "drop(lease);"),
    (KURA_RETAINED_PATH, "    pub(crate) fn retire_notices(",
     "self.lease.is_none()", "true"),
    (KURA_LEASE_PATH, "impl KuraPublicationReleases",
     "kura.prune_lock.deferred_releases()", "kura.sidecar_lock.deferred_releases()"),
    (KURA_LEASE_PATH, "impl KuraPublicationReleases",
     "source: kura.instance_identity()", "source: other.instance_identity()"),
    (KURA_LEASE_PATH, "impl KuraPublicationReleases",
     "self.claims.append(std::mem::take(&mut cleanup.claims));", "drop(std::mem::take(&mut cleanup.claims));"),
    (KURA_LEASE_PATH, "impl KuraPublicationReleases",
     "notice.try_merge_into(batch).is_ok()", "notice.try_merge_into(other).is_ok()"),
    (KURA_LEASE_PATH, "fn prepare_publication_fences<'kura>(",
     "self.raw_geometry_claim.begin_publication();", ""),
    (KURA_LEASE_PATH, "fn prepare_publication_fences<'kura>(",
     "fences.claims = Some(&self.raw_geometry_claim);", "fences.claims = Some(&other.raw_geometry_claim);"),
    (KURA_LEASE_PATH, "fn prepare_publication_fences<'kura>(",
     'fences.sidecar = Some(acquire("sidecar_lock", &self.sidecar_lock)?);', ""),
    (KURA_RETAINED_PATH, "pub(crate) fn new(kura: &'kura Kura)",
     "KuraPublicationReleases::new(kura)", "KuraPublicationReleases::new(other)"),
    (KURA_RETAINED_PATH, "    pub(crate) fn retire_notices(",
     "KuraPublicationReleases::new(self.kura)", "KuraPublicationReleases::new(other)"),
    (KURA_RETAINED_PATH, "    fn release_into(",
     "releases.claims.append(gate.end_publication());", "drop(gate.end_publication());"),
    (KURA_RETAINED_PATH, "    fn release_into(",
     "releases.claims.append(gate.end_publication());", ""),
    (KURA_RETAINED_PATH, "    fn release_into(",
     ".zip(&mut releases.fences)", ".zip(&mut other.fences)"),
    (KURA_RAW_CLAIM_PATH, "impl RawGeometryReleases",
     "self.push(signal);", "signal.released.send_replace(true);"),
    (KURA_RAW_CLAIM_PATH, "impl RawGeometryReleases",
     "*signal.next.lock() = self.head.take();", "drop(self.head.take());"),
    (KURA_RAW_CLAIM_PATH, "impl RawGeometryReleases",
     "self.head = signal.next.lock().take();", "self.head = None;"),
    (KURA_RAW_CLAIM_PATH, "impl Drop for RawGeometryReleases",
     "signal.released.send_replace(true);", "std::mem::forget(signal);"),
    (KURA_RAW_CLAIM_PATH, "pub(in crate::kura) fn end_publication(",
     "std::mem::take(&mut state.releases)", "{ drop(std::mem::take(&mut state.releases)); RawGeometryReleases::default() }"),
    (KURA_RAW_CLAIM_PATH, "pub(in crate::kura) fn begin_publication(",
     "state.publication = true;", "state.publication = false;"),
    (KURA_RAW_CLAIM_PATH, "fn release(&self, abandoned: bool)",
     "state.releases.push(Arc::clone(&self.signal));", "immediate.push(Arc::clone(&self.signal));"),
    (KURA_RAW_CLAIM_PATH, "fn release(&self, abandoned: bool)",
     'state.publication && !cfg!(all(test, sumeragi_core_mutation = "HC352"))', "false"),
    (KURA_LEASE_PATH, None,
     "pub struct KuraPublicationReleases {", "pub(super) struct KuraPublicationReleases {"),
    (KURA_RAW_CLAIM_PATH, None,
     "pub struct RawGeometryReleases {", "pub(super) struct RawGeometryReleases {"),
    (KURA_CALLBACK_TESTS_PATH,
     "fn original_kura_partial_refusal_callbacks_follow_all_state_siblings()",
     "check_kura_release(true, false);", "check_kura_release(false, false);"),
    (KURA_CALLBACK_TESTS_PATH,
     "fn original_kura_unwind_callbacks_follow_all_state_siblings()",
     "check_kura_release(false, true);", "check_kura_release(false, false);"),
))
@pytest.mark.parametrize("decoy", ("", "/* {original} */"))
def test_publication_keeps_original_kura_release_custody(
    path: str, declaration: str | None, original: str, replacement: str, decoy: str,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Foreign, early, blocking, or lost ownership fails even with an intact comment."""
    original_read = guard.read
    source = original_read(path)
    publication = original_read(PUBLICATION_PATH)
    guard.require_publication_kura_cleanup(publication)
    body = source if declaration is None else guard.rust_item(source, declaration, path)
    assert body.count(original) == 1
    changed = source.replace(body, body.replace(
        original, decoy.format(original=original) + replacement, 1), 1)
    assert changed != source
    monkeypatch.setattr(guard, "read", lambda requested:
                        changed if requested == path else original_read(requested))
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_publication_kura_cleanup(changed if path == PUBLICATION_PATH else publication)


DAEMON_PREPARE_CALL = """PreparedStartup::prepare(
            config,
            genesis,
            runtime_deps.sumeragi_pq_finality.as_deref(),
        )"""
DAEMON_PINNED_PREPARE = f"Box::pin({DAEMON_PREPARE_CALL})"
DAEMON_AWAITED_PREPARE = f"{DAEMON_PINNED_PREPARE}\n        .await?"


@pytest.mark.parametrize("original,replacement", (
    (DAEMON_AWAITED_PREPARE, f"{DAEMON_PINNED_PREPARE}.await.unwrap()"),
    ("            config,", "            other_config,"),
    ("            genesis,", "            other_genesis,"),
    ("runtime_deps.sumeragi_pq_finality.as_deref()", "None"),
    ("            prepared,", "            other_prepared,"),
    ("            runtime_deps,", "            other_runtime_deps,"),
    ("            musubi_publication_factory,", "            other_factory,"),
    ("        .await\n", "\n"),
))
def test_threshold_startup_delegates_only_its_prepared_runtime(
    original: str, replacement: str,
) -> None:
    """The public startup wrapper must await activation of its exact prepared inputs."""
    runtime_deps, daemon = _readiness_sources()
    guard.require_threshold_signer_startup_readiness(runtime_deps, daemon)
    body = guard.rust_item(daemon, "pub(crate) async fn start_with_runtime_deps(", DAEMON_PATH)
    assert body.count(original) == 1
    changed = daemon.replace(body, body.replace(original, replacement, 1), 1)
    with pytest.raises(RuntimeError, match="propagate original preparation"):
        guard.require_threshold_signer_startup_readiness(runtime_deps, changed)


def test_retired_parliament_release_exposure_baseline_and_entrypoint() -> None:
    """Retirement is source absence, not qualification of a replacement protocol."""
    guard.require_retired_parliament_release_exposure()
    tree = ast.parse(inspect.getsource(guard.main))
    calls = [node for node in ast.walk(tree) if isinstance(node, ast.Call)
             and isinstance(node.func, ast.Name)
             and node.func.id == "require_retired_parliament_release_exposure"]
    assert len(calls) == 1 and not calls[0].args


def test_anonymous_ballot_public_route_baseline_and_entrypoint() -> None:
    """Check the public submission and evidence surfaces independently of live qualification."""
    guard.require_anonymous_ballot_public_route()
    assert [row[1:3] for row in guard.ANONYMOUS_BALLOT_PUBLIC_ROUTES] == [
        ("governance.anonymous_ballot.submit", "/v1/gov/anonymous-ballots"),
        ("governance.application_poll.submit", "/v1/gov/anonymous-ballots/polls"),
    ]
    assert [row[1:3] for row in guard.ANONYMOUS_BALLOT_PUBLIC_READS] == [
        ("governance.anonymous_ballot.board.read", "/v1/gov/anonymous-ballots/boards/{scope}"),
        ("governance.application_poll.read", "/v1/gov/anonymous-ballots/polls/{session}"),
        ("governance.application_poll.page", "/v1/gov/anonymous-ballots/polls/{session}/pages/{page}"),
        ("governance.anonymous_ballot.attempt.read",
         "/v1/gov/anonymous-ballots/attempts/{governance_attempt_id}"),
    ]
    tree = ast.parse(inspect.getsource(guard.main))
    calls = [node for node in ast.walk(tree) if isinstance(node, ast.Call)
             and isinstance(node.func, ast.Name)
             and node.func.id == "require_anonymous_ballot_public_route"]
    assert len(calls) == 1 and not calls[0].args
    # The baseline Parliament route pins are a separate, unchanged rule.
    guard.require_retired_parliament_release_exposure()


_BALLOT_CATALOG = "crates/iroha_torii_shared/src/route_catalog.rs"
_BALLOT_TORII = "crates/iroha_torii/src/lib.rs"
_BALLOT_GOV = "crates/iroha_torii/src/gov.rs"
_POLL_HISTORY = "crates/iroha_core/src/governance/application_poll/history.rs"


@pytest.mark.parametrize("path,original,replacement,message", (
    # The descriptor: admission class, credential, effect, path and the exact route set.
    (_BALLOT_CATALOG, '"governance.anonymous_ballot.submit",\n        HttpMethod::Post,',
     '"governance.anonymous_ballot.submit",\n        HttpMethod::Get,', "SUBMIT descriptor changed"),
    (_BALLOT_CATALOG, '"governance.application_poll.submit",\n        HttpMethod::Post,',
     '"governance.application_poll.submit",\n        HttpMethod::Get,', "POLL_SUBMIT descriptor changed"),
    (_BALLOT_CATALOG, '"/v1/gov/anonymous-ballots",\n        ApiSurface::Public,\n        Listener::Torii,\n'
     "        RouteEffect::Mutation,\n        AdmissionPolicy::AnonymousBallotProof,",
     '"/v1/gov/anonymous-ballots",\n        ApiSurface::Public,\n        Listener::Torii,\n'
     "        RouteEffect::Mutation,\n        AdmissionPolicy::AuthenticatedAccount,", "SUBMIT descriptor changed"),
    (_BALLOT_CATALOG, '"/v1/gov/anonymous-ballots/polls",\n        ApiSurface::Public,\n        Listener::Torii,\n'
     "        RouteEffect::Mutation,\n        AdmissionPolicy::AnonymousBallotProof,",
     '"/v1/gov/anonymous-ballots/polls",\n        ApiSurface::Public,\n        Listener::Torii,\n'
     "        RouteEffect::Mutation,\n        AdmissionPolicy::Public,", "POLL_SUBMIT descriptor changed"),
    (_BALLOT_CATALOG, '"/v1/gov/anonymous-ballots",', '"/v1/gov/anonymous-ballots/{nullifier}",',
     "route path set changed"),
    (_BALLOT_CATALOG, "    pub const GOV_ANONYMOUS_BALLOT_SUBMIT: RouteDescriptor",
     "    pub const GOV_ANONYMOUS_BALLOT_STATUS: &str = \"status\";\n"
     "    pub const GOV_ANONYMOUS_BALLOT_SUBMIT: RouteDescriptor",
     "route definition/registry set changed"),
    # The mount and the handler: no caller credential, no ordinary permit, its own bounds.
    (_BALLOT_TORII, "limited_unauthenticated_post(handler_gov_anonymous_ballot_submit, anonymous_ballot_body_limit);",
     "limited_public_post(handler_gov_anonymous_ballot_submit, anonymous_ballot_body_limit);",
     "SUBMIT mount changed"),
    (_BALLOT_TORII, "limited_unauthenticated_post(handler_gov_application_poll_submit, anonymous_ballot_body_limit);",
     "limited_public_post(handler_gov_application_poll_submit, anonymous_ballot_body_limit);",
     "POLL_SUBMIT mount changed"),
    (_BALLOT_TORII, "submit_ballot(app, request, true).await",
     "submit_ballot(app, request, false).await", "POLL_SUBMIT submission wrapper changed"),
    (_BALLOT_TORII, "submit_ballot(app, request, false).await",
     "let _ = request.headers(); submit_ballot(app, request, false).await", "SUBMIT submission wrapper changed"),
    (_BALLOT_TORII, "if !iroha_core::governance::application_poll::is_threshold_ballot(",
     "if iroha_core::governance::application_poll::is_threshold_ballot(", "submit_ballot must contain"),
    (_BALLOT_TORII, "    let format = early_rejection_response_format(request.headers());\n    let throttled = ||",
     "    let format = early_rejection_response_format(request.headers());\n"
     "    let _ = validate_api_token(app.as_ref(), request.headers());\n    let throttled = ||",
     "reads a caller credential or an ordinary permit: validate_api_token"),
    (_BALLOT_TORII, "        app.anonymous_ballot_ingress_inflight\n            .clone()\n            .acquire_owned()",
     "        app.transaction_ingress_compute_inflight\n            .clone()\n            .acquire_owned()",
     "reads a caller credential or an ordinary permit: transaction_ingress_compute_inflight"),
    # The shared body reader gets an empty header map, so it learns no caller address.
    (_BALLOT_TORII, "        &HeaderMap::new(),\n        request.into_body(),\n        app.anonymous_ballot_max_body_bytes,",
     "        request.headers(),\n        request.into_body(),\n        app.anonymous_ballot_max_body_bytes,",
     "must read its body once, without a caller address"),
    (_BALLOT_TORII, "    let format = early_rejection_response_format(request.headers());\n    let throttled = || Error::ProofRateLimited",
     "    let caller: &HeaderMap = request.headers();\n"
     "    let format = early_rejection_response_format(caller);\n    let throttled = || Error::ProofRateLimited",
     "reads a caller credential or an ordinary permit: HeaderMap"),
    # The account-authenticated entrypoint route stays closed, before any token is read.
    (_BALLOT_TORII, 'code: "anonymous_ballot_route_required",', 'code: "anonymous_ballot_accepted_here",',
     "must refuse a ballot before any token"),
    # The listener-token exemption is exact and never applies on a private root.
    (_BALLOT_TORII, "if !app.is_private_root() && is_anonymous_ballot_submission_route(&req) {",
     "if is_anonymous_ballot_submission_route(&req) {", "listener-token exemption changed"),
    (_BALLOT_TORII, "id == route_catalog::runtime_governance::GOV_ANONYMOUS_BALLOT_SUBMIT.stable_route_id()",
     "id != route_catalog::runtime_governance::GOV_ANONYMOUS_BALLOT_SUBMIT.stable_route_id()",
     "route predicate changed"),
    (_BALLOT_TORII, "id == route_catalog::runtime_governance::GOV_APPLICATION_POLL_SUBMIT.stable_route_id()",
     "id == route_catalog::runtime_governance::GOV_APPLICATION_POLL_PAGE.stable_route_id()",
     "route predicate changed"),
    # Public GETs can select a whole board, an attempt, a poll or one bounded page.
    (_BALLOT_CATALOG, '"/v1/gov/anonymous-ballots/boards/{scope}",',
     '"/v1/gov/anonymous-ballots/boards/{scope}/{nullifier}",', "route path set changed"),
    (_BALLOT_TORII, "public_get(handler_gov_anonymous_ballot_board_read);",
     "public_post(handler_gov_anonymous_ballot_board_read);", "BOARD_READ mount changed"),
    (_BALLOT_CATALOG, '"/v1/gov/anonymous-ballots/polls/{session}",',
     '"/v1/gov/anonymous-ballots/polls/{session}/{account}",', "route path set changed"),
    (_BALLOT_TORII, "public_get(handler_gov_application_poll_read);",
     "public_post(handler_gov_application_poll_read);", "POLL_READ mount changed"),
    (_BALLOT_CATALOG, '"/v1/gov/anonymous-ballots/polls/{session}/pages/{page}",',
     '"/v1/gov/anonymous-ballots/polls/{session}/pages/{nullifier}",', "route path set changed"),
    (_BALLOT_TORII, "public_get(handler_gov_application_poll_page);",
     "public_post(handler_gov_application_poll_page);", "POLL_PAGE mount changed"),
    (_BALLOT_TORII, "application_poll_evidence(app, headers, remote, session, Some(page)).await",
     "application_poll_evidence(app, headers, remote, session, Some(0)).await",
     "POLL_PAGE requires only the original public path parameters"),
    (_BALLOT_TORII, "AxPath(session): AxPath<String>,\n) -> Result<Response, Error> {\n    application_poll_evidence(",
     "AxPath(session): AxPath<String>, Query(id): Query<String>,\n) -> Result<Response, Error> {\n    application_poll_evidence(",
     "POLL_READ requires only the original public path parameters"),
    (_BALLOT_TORII, "Arc::clone(&app.anonymous_ballot_ingress_inflight)",
     "Arc::clone(&app.transaction_ingress_compute_inflight)", "application poll must read one committed session"),
    ("crates/iroha_core/src/governance/application_poll.rs", "hex::encode(seat.1)",
     "hex::encode(seat.0)", "application poll must project bounded public records"),
    (_POLL_HISTORY, "const PAGE_SIZE: usize = 2;", "const PAGE_SIZE: usize = 100;",
     "application poll requires bounded canonical evidence"),
    (_POLL_HISTORY, ".map(|(_, seat)| Value::String(hex::encode(seat)))",
     ".map(|(authority, _)| Value::String(hex::encode(authority)))",
     "application poll requires bounded canonical evidence"),
    (_POLL_HISTORY, "rows.sort_unstable_by_key(|row| (row.height, row.position))",
     "rows.sort_unstable_by_key(|row| (row.position, row.height))",
     "application poll requires bounded canonical evidence"),
    (_POLL_HISTORY, "block.network_entrypoint_at(position)", "block.network_entrypoint_at(0)",
     "application poll requires bounded canonical evidence"),
    (_POLL_HISTORY, "digest(&[frame.as_bytes()]) != self.hash", "false",
     "application poll requires bounded canonical evidence"),
    (_BALLOT_GOV, "pub fn handle_gov_anonymous_ballot_board_read(\n    state: &iroha_core::state::State,\n    scope: &str,\n)",
     "pub fn handle_gov_anonymous_ballot_board_read(\n    state: &iroha_core::state::State,\n    scope: &str,\n    nullifier: &str,\n)",
     "takes more than its one public path parameter"),
    (_BALLOT_GOV, "    norito::core::to_bytes_bounded(attempt, MAX_ANONYMOUS_PARLIAMENT_ATTEMPT_READ_BYTES_V1)",
     "    norito::core::to_bytes(attempt)", "must project one bounded committed record"),
))
def test_anonymous_ballot_public_route_refuses_another_shape(
    path: str, original: str, replacement: str, message: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """The proof-admitted route keeps its exact account- and session-free shape."""
    guard.require_anonymous_ballot_public_route()
    source = guard.read(path)
    assert source.count(original) == 1, original
    mutated = source.replace(original, replacement, 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda p: mutated if p == path else original_read(p))
    with pytest.raises(RuntimeError, match=re.escape(message)):
        guard.require_anonymous_ballot_public_route()


@pytest.mark.parametrize("mutation", ("method", "operation", "disabled", "foreign_owner", "unterminated"))
def test_current_parliament_route_descriptors_keep_value_and_live_owner(
    mutation: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Semicolon descriptors retain their authentication, value and original module."""
    guard.require_retired_parliament_release_exposure()
    path = "crates/iroha_torii_shared/src/route_catalog.rs"
    source = guard.read(path)
    start = source.index("pub const GOV_PARLIAMENT_ATTEMPT_DRAFT:")
    end = source.index(";", start) + 1
    descriptor = source[start:end]
    if mutation == "method":
        changed = descriptor.replace("app_signed_post(", "app_public_read_post(", 1)
    elif mutation == "operation":
        changed = descriptor.replace("governance.parliament.attempt.draft", "foreign.operation", 1)
    elif mutation == "disabled":
        changed = "#[cfg(any())]\n" + descriptor
    elif mutation == "foreign_owner":
        changed = "mod foreign {\n" + descriptor + "\n}"
    else:
        changed = descriptor[:-1]
    assert changed != descriptor
    original_read = guard.read
    mutated = source[:start] + changed + source[end:]
    monkeypatch.setattr(guard, "read", lambda p: mutated if p == path else original_read(p))
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_retired_parliament_release_exposure()


@pytest.mark.parametrize("path,insertion", (
    ("crates/iroha_torii/src/lib.rs", "mod parliament_tle_release;"),
    ("crates/iroha_torii/src/lib.rs", "fn handler_gov_parliament_tle_partial_release() {}"),
    ("crates/iroha_torii/src/gov.rs", "fn handle_gov_parliament_tle_release_context_read() {}"),
    ("crates/irohad/src/main.rs", "fn revived() { deps.with_parliament_tle_release_coordinator(provider); }"),
    (DAEMON_PATH, "fn policy() { expose(config.gov.parliament_tle_key_lifecycle); }"),
    (DAEMON_PATH, "fn policy() { expose(config.gov.parliament_tle_partial_release_signer_provider_revision); }"),
    (RUNTIME_DEPS_PATH, "fn with_parliament_tle_partial_release_signer() {}"),
    ("crates/iroha_torii_shared/src/route_catalog.rs", 'const RENAMED: &str = "/v1/gov/parliament/ballots/{ballot_attempt_id}/partial-release";'),
    ("crates/iroha_torii_shared/src/route_catalog.rs", 'const RENAMED: &str = "/v1/gov/parliament/new-release";'),
))
@pytest.mark.parametrize("disabled", (False, True))
def test_retired_parliament_release_exposure_refuses_resurrection(
    path: str, insertion: str, disabled: bool, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Original symbols and renamed Parliament routes cannot return, even disabled."""
    guard.require_retired_parliament_release_exposure()
    source = guard.read(path)
    changed = source + "\n" + ("#[cfg(any())]\n" if disabled else "") + insertion
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda p: changed if p == path else original_read(p))
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_retired_parliament_release_exposure()


@pytest.mark.parametrize("path,original,replacement", (
    ("crates/iroha_torii/src/lib.rs", "canonical_account_get(handler_gov_parliament_attempt_read, app_state, 0)",
     "canonical_account_get(renamed_release_handler, app_state, 0)"),
    ("crates/iroha_torii/src/lib.rs", "crate::gov::handle_gov_parliament_attempt_draft(body).await",
     "renamed_release_work(body).await"),
    ("crates/iroha_torii/src/gov.rs", "if matches!(proposal, ProposalKind::EconomicMandate(_)) {",
     "if false {"),
    ("crates/iroha_torii/src/gov/anonymous_drafts.rs",
     "    super::reject_economic_draft(&instruction.proposal)?;", ""),
    ("crates/iroha_torii/src/gov.rs", "    reject_economic_draft(&body.proposal)?;\n",
     ""),
    ("crates/iroha_torii/src/gov.rs", "    let transition_kind = body.transition.kind();",
     "    release_share_inline(); let transition_kind = body.transition.kind();"),
    (DAEMON_PATH, ".with_vpn_relay_trust(vpn_relay_trust);", ".with_renamed_release_provider(provider).with_vpn_relay_trust(vpn_relay_trust);"),
    (DAEMON_PATH, ".with_private_settlement_phase_signer(private_phase_signer);",
     ".with_private_settlement_phase_signer(private_phase_signer).with_renamed_release_provider(provider);"),
    (DAEMON_PATH, ".with_private_settlement_phase_signer(private_phase_signer);",
     ".with_renamed_release_provider(provider).with_private_settlement_phase_signer(private_phase_signer);"),
    (DAEMON_PATH, "runtime_deps.with_solana_attestor(attestor)",
     "runtime_deps.with_solana_attestor(attestor).with_renamed_release_provider(provider)"),
    (DAEMON_PATH, "if let Some(attestor) = solana_attestor {",
     "if let Some(attestor) = other_attestor {"),
    (DAEMON_PATH, "runtime_deps.with_solana_attestor(attestor)\n        } else {\n            runtime_deps",
     "runtime_deps.with_solana_attestor(attestor)\n        } else {\n            other_deps"),
    ("crates/iroha_torii/src/lib.rs", "self.solana_attestor = Some(attestor);",
     "self.solana_attestor = Some(attestor); self.release_share_inline();"),
    ("crates/iroha_torii/src/lib.rs", "    pub fn with_solana_attestor(",
     "    #[cfg(any())]\n    pub fn with_solana_attestor("),
))
def test_retired_release_cannot_hide_in_current_registered_owners(
    path: str, original: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Exact current handlers and startup construction refuse renamed/inlined work."""
    guard.require_retired_parliament_release_exposure()
    source = guard.read(path)
    assert source.count(original) == 1
    changed = source.replace(original, replacement, 1)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda p: changed if p == path else original_read(p))
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_retired_parliament_release_exposure()


def test_retired_release_service_file_cannot_return(tmp_path, monkeypatch: pytest.MonkeyPatch) -> None:
    """Even an unregistered old service file is forbidden; no repository file is written."""
    target = tmp_path / guard.RETIRED_TORII_RELEASE_PATH
    target.parent.mkdir(parents=True)
    target.write_text("// restored service\n")
    monkeypatch.setattr(guard, "ROOT", tmp_path)
    with pytest.raises(RuntimeError, match="retired public Parliament module remains"):
        guard.require_retired_parliament_release_exposure()


DAEMON_BOXED_ENTRY = "pub(crate) async fn start_with_runtime_deps("


@pytest.mark.parametrize("original,replacement", (
    (DAEMON_PINNED_PREPARE, DAEMON_PREPARE_CALL),
    ("Box::pin(Self::activate_with_runtime_deps(", "Self::activate_with_runtime_deps("),
    (DAEMON_AWAITED_PREPARE, DAEMON_PINNED_PREPARE),
    (DAEMON_AWAITED_PREPARE, f"{DAEMON_PINNED_PREPARE}.await.ok()"),
    ("runtime_deps.sumeragi_pq_finality.as_deref()", "None"),
    ("runtime_deps.sumeragi_pq_finality.as_deref()", "other.sumeragi_pq_finality.as_deref()"),
    ("runtime_deps.sumeragi_pq_finality.as_deref()", "other_runtime_deps.sumeragi_pq_finality.as_deref()"),
    ("runtime_deps.sumeragi_pq_finality.as_deref()", "runtime_deps.sumeragi_pq_finality.take().as_deref()"),
    ("let prepared = Box::pin", "return Err(fake_error); let prepared = Box::pin"),
    ("let prepared = Box::pin", "let prepared = if false { Box::pin"),
    ("let prepared = Box::pin", "let prepared = other_prepare(); let _unused = Box::pin"),
    ("        Box::pin(Self::activate_with_runtime_deps(", "        let _ = async { Box::pin(Self::activate_with_runtime_deps("),
    ("        Box::pin(Self::activate_with_runtime_deps(", "        drop(prepared); Box::pin(Self::activate_with_runtime_deps("),
    ("            prepared,", "            prepared.clone(),"),
    ("            logger,", "            foreign_logger,"),
    ("            shutdown_signal,", "            foreign_shutdown_signal,"),
    ("            runtime_deps,", "            IrohaRuntimeDeps::default(),"),
    ("            musubi_publication_factory,", "            None,"),
    ("        .await\n", "        .await.map_err(|_| replacement_error)\n"),
    ("        .await\n", "        .await?; Ok(fake_result)\n"),
    ("runtime_deps: IrohaRuntimeDeps", "runtime_deps: ForeignRuntimeDeps"),
    ("prepared = Box::pin", "prepared = HostileBox::pin"),
))
@pytest.mark.parametrize("retain_comment", (False, True))
def test_daemon_boxed_startup_rejects_changed_handoff(
    original: str, replacement: str, retain_comment: bool,
) -> None:
    """Both exact pins, awaits, original owners and error propagation remain mandatory."""
    runtime_deps, daemon = _readiness_sources()
    item = guard.rust_item(daemon, DAEMON_BOXED_ENTRY, DAEMON_PATH)
    assert item.count(original) == 1
    changed = item.replace(original, ("/* " + original + " */" if retain_comment else "") + replacement, 1)
    # Removing the activation Box requires removing its matching close parenthesis.
    if original == "Box::pin(Self::activate_with_runtime_deps(":
        changed = changed.replace("        ))\n        .await\n", "        )\n        .await\n", 1)
    daemon = daemon.replace(item, changed, 1)
    with pytest.raises(RuntimeError, match="propagate original preparation"):
        guard.require_threshold_signer_startup_readiness(runtime_deps, daemon)


@pytest.mark.parametrize("mode", ("disabled", "foreign", "macro", "raw_duplicate", "comment_only", "qualifier"))
def test_daemon_boxed_startup_rejects_nonoriginal_owner(mode: str) -> None:
    """An intact boxed body outside the unconditional original Iroha impl is refused."""
    runtime_deps, daemon = _readiness_sources()
    item = guard.rust_item(daemon, DAEMON_BOXED_ENTRY, DAEMON_PATH)
    if mode == "disabled":
        changed = daemon.replace(item, "#[cfg(any())]\n" + item, 1)
    elif mode == "foreign":
        changed = daemon.replace(item, "", 1) + "\nimpl ForeignIroha {\n" + item + "\n}"
    elif mode == "macro":
        changed = daemon.replace(item, "macro_rules! unused { () => {\n" + item + "\n} }", 1)
    elif mode == "raw_duplicate":
        raw = item.replace("fn start_with_runtime_deps(", "fn r#start_with_runtime_deps(", 1)
        changed = daemon.replace(item, raw + "\n#[cfg(any())]\n" + item, 1)
    elif mode == "comment_only":
        changed = daemon.replace(item, "/* " + item + " */", 1)
    else:
        changed = daemon.replace(item, item.replace("pub(crate) async fn", "pub(crate) unsafe async fn", 1), 1)
    with pytest.raises(RuntimeError, match=re.escape(DAEMON_PATH)):
        guard.require_threshold_signer_startup_readiness(runtime_deps, changed)


def test_daemon_boxed_startup_accepts_only_presentation_changes() -> None:
    """Spacing and comments do not change the pinned boxed entry semantics."""
    runtime_deps, daemon = _readiness_sources()
    item = guard.rust_item(daemon, DAEMON_BOXED_ENTRY, DAEMON_PATH)
    changed = item.replace("let prepared = Box::pin", "let /* original prepared owner */ prepared =\n Box :: pin", 1)
    guard.require_threshold_signer_startup_readiness(runtime_deps, daemon.replace(item, changed, 1))


BEACON_BORROW_PATHS = (guard.EPOCH_BEACON_PATH, guard.BEACON_PRODUCER_PATH, guard.BEACON_CONTROL_PATH)


def _beacon_borrow_sources() -> dict[str, str]:
    return {path: guard.read(path) for path in BEACON_BORROW_PATHS}


def test_beacon_borrow_preserves_original_demanded_witness() -> None:
    """The current original producer delegates its exact borrowed pulse to the live codec."""
    guard.require_beacon_borrowed_witness(*_beacon_borrow_sources().values())


def test_beacon_borrow_is_required_by_executed_beacon_guard() -> None:
    """The main-wired demand guard calls this boundary once with the live codec read."""
    body = ast.parse(inspect.getsource(guard.require_parliament_beacon_requirement))
    calls = [node for node in ast.walk(body) if isinstance(node, ast.Call)
             and isinstance(node.func, ast.Name) and node.func.id == "require_beacon_borrowed_witness"]
    assert len(calls) == 1
    assert ast.unparse(calls[0]) == "require_beacon_borrowed_witness(beacon, producer, read(BEACON_CONTROL_PATH))"


@pytest.mark.parametrize("original,replacement", (
    ("&self,", "&mut self,"),
    ("context: &ControlWitnessContext", "context: &ForeignContext"),
    ("instance: self.instance", "instance: other.instance"),
    ("epoch: context.epoch", "epoch: other.epoch"),
    ("height: context.height", "height: other.height"),
    ("parent_hash: context.parent_hash", "parent_hash: other.parent_hash"),
    ("parent_result: context.parent_result", "parent_result: other.parent_result"),
    ("if self.prepared.as_ref() != Some(&source)", "if false"),
    ("return Err(NativeBeaconError::Context);", "return Ok(ControlWitness::empty());"),
    ("*original == source", "true"),
    ("self.pq_election == Some(source)", "true"),
    ("let pulse = match &self.active", "return Ok(ControlWitness::empty()); let pulse = match &self.active"),
    ("None => None", "None => Some(foreign_pulse)"),
    ("Some(active.finalized.ok_or(NativeBeaconError::AwaitingShares {\n                height: context.height,\n            })?)", "active.finalized"),
    ("control::encode(pulse.as_ref())", "control::encode(None)"),
    ("control::encode(pulse.as_ref())", "control::encode(pulse)"),
    ("control::encode(pulse.as_ref())", "control::encode(other.as_ref())"),
    ("control::encode(pulse.as_ref())", "let pulse = None; control::encode(pulse.as_ref())"),
    ("control::encode(pulse.as_ref())", "if false { return Ok(ControlWitness::empty()); } control::encode(pulse.as_ref())"),
    (".map_err(NativeBeaconError::from)", ".or_else(|_| Ok(ControlWitness::empty()))"),
))
@pytest.mark.parametrize("retain_comment", (False, True))
def test_beacon_borrow_rejects_changed_prepared_handoff(
    original: str, replacement: str, retain_comment: bool,
) -> None:
    """Every source field, actual finalized pulse and typed failure remain in the exact live body."""
    sources = _beacon_borrow_sources()
    path = guard.BEACON_PRODUCER_PATH
    item = guard.rust_item(sources[path], "pub(crate) fn build(", path)
    assert original in item
    changed = item.replace(original, ("/* " + original + " */" if retain_comment else "") + replacement, 1)
    sources[path] = sources[path].replace(item, changed, 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_beacon_borrowed_witness(*sources.values())


@pytest.mark.parametrize("original,replacement", (
    ("Option<&Pulse>", "Option<Pulse>"),
    ("Option<&Pulse>", "Option<&ForeignPulse>"),
    ("let mut witness = ControlWitness::empty();", "return Ok(ControlWitness::empty()); let mut witness = ControlWitness::empty();"),
    ("if let Some(pulse) = pulse", "if let Some(pulse) = None"),
    ("write_canonical_to_writer(pulse, &mut witness)?", "write_canonical_to_writer(&pulse, &mut witness)?"),
    ("write_canonical_to_writer(pulse, &mut witness)?", "write_canonical_to_writer(foreign_pulse, &mut witness)?"),
    ("write_canonical_to_writer(pulse, &mut witness)?", "write_canonical_to_writer(pulse, &mut foreign_witness)?"),
    ("write_canonical_to_writer(pulse, &mut witness)?", "write_canonical_to_writer(pulse, &mut witness).ok()"),
    ("Ok(witness)", "Ok(ControlWitness::empty())"),
))
@pytest.mark.parametrize("retain_comment", (False, True))
def test_beacon_borrow_rejects_changed_codec_handoff(
    original: str, replacement: str, retain_comment: bool,
) -> None:
    """A borrowed pulse reaches the returned witness through the exact fallible canonical writer."""
    sources = _beacon_borrow_sources()
    path = guard.BEACON_CONTROL_PATH
    item = guard.rust_item(sources[path], "pub fn encode(", path)
    assert item.count(original) == 1
    changed = item.replace(original, ("/* " + original + " */" if retain_comment else "") + replacement, 1)
    sources[path] = sources[path].replace(item, changed, 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_beacon_borrowed_witness(*sources.values())


@pytest.mark.parametrize("path,visibility,name", (
    (guard.BEACON_PRODUCER_PATH, "pub(crate)", "build"),
    (guard.BEACON_CONTROL_PATH, "pub", "encode"),
))
@pytest.mark.parametrize("mode", ("disabled", "foreign", "macro", "raw_duplicate", "comment_only", "qualifier", "inner_cfg"))
def test_beacon_borrow_rejects_nonoriginal_owner(path: str, visibility: str, name: str, mode: str) -> None:
    """Disabled, shadowed, foreign and quoted owners cannot stand in for the live entry."""
    sources = _beacon_borrow_sources()
    item = guard.rust_item(sources[path], visibility + " fn " + name + "(", path)
    if mode == "disabled":
        changed = "#[cfg(any())]\n" + item
    elif mode == "foreign":
        changed = "mod foreign {\n" + item + "\n}"
    elif mode == "macro":
        changed = "macro_rules! unused { () => {\n" + item + "\n} }"
    elif mode == "raw_duplicate":
        changed = item.replace("fn " + name + "(", "fn r#" + name + "(", 1) + "\n#[cfg(any())]\n" + item
    elif mode == "comment_only":
        changed = "/* " + item + " */"
    elif mode == "qualifier":
        changed = item.replace(visibility + " fn", visibility + " unsafe fn", 1)
    else:
        sources[path] = "#![cfg(any())]\n" + sources[path]
        changed = item
    sources[path] = sources[path].replace(item, changed, 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_beacon_borrowed_witness(*sources.values())


@pytest.mark.parametrize("path,route", (
    (guard.EPOCH_BEACON_PATH, "pub mod control;"),
    (guard.EPOCH_BEACON_PATH, "pub mod producer;"),
    (guard.BEACON_PRODUCER_PATH, "use super::control;"),
))
@pytest.mark.parametrize("mode", ("disabled", "nested", "comment_only", "duplicate"))
def test_beacon_borrow_rejects_disconnected_route(path: str, route: str, mode: str) -> None:
    """Direct module declarations and the producer's codec import remain unconditional and unique."""
    sources = _beacon_borrow_sources()
    if mode == "disabled":
        replacement = "#[cfg(any())]\n" + route
    elif mode == "nested":
        replacement = "mod other { " + route + " }"
    elif mode == "comment_only":
        replacement = "/* " + route + " */"
    else:
        replacement = route + "\n#[cfg(any())]\n" + route
    assert sources[path].count(route) == 1
    sources[path] = sources[path].replace(route, replacement, 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_beacon_borrowed_witness(*sources.values())


@pytest.mark.parametrize("original,replacement", (
    ("FinalizedGlobalThresholdBeaconPulseV1 as Pulse", "ForeignPulse as Pulse"),
    ("use iroha_sumeragi::types::", "use foreign_types::"),
    ("fn limits()", "macro_rules! hidden { () => {} }\nfn limits()"),
))
def test_beacon_borrow_rejects_changed_codec_module(original: str, replacement: str) -> None:
    """The defining codec's imports and macros are covered by its complete token pin."""
    sources = _beacon_borrow_sources()
    path = guard.BEACON_CONTROL_PATH
    assert sources[path].count(original) == 1
    sources[path] = sources[path].replace(original, replacement, 1)
    with pytest.raises(RuntimeError, match="defining module tokens"):
        guard.require_beacon_borrowed_witness(*sources.values())


def test_beacon_borrow_accepts_only_presentation_changes() -> None:
    """Comments and code spacing leave the exact handoff and full codec token sequence intact."""
    sources = _beacon_borrow_sources()
    for path in sources:
        sources[path] = "/* fn r#encode() {} impl Foreign { fn build() {} } */\n" + sources[path]
    assert sources[guard.EPOCH_BEACON_PATH].count("pub mod control;") == 1
    sources[guard.EPOCH_BEACON_PATH] = sources[guard.EPOCH_BEACON_PATH].replace("pub mod control;", "pub  mod /* codec */ control ;")
    sources[guard.BEACON_PRODUCER_PATH] = sources[guard.BEACON_PRODUCER_PATH].replace("control::encode(pulse.as_ref())", "control :: encode ( pulse . as_ref ( ) )")
    sources[guard.BEACON_CONTROL_PATH] = sources[guard.BEACON_CONTROL_PATH].replace("write_canonical_to_writer(pulse,", "write_canonical_to_writer( /* exact pulse */ pulse ,")
    guard.require_beacon_borrowed_witness(*sources.values())


@pytest.mark.parametrize("declaration,edits", (
    ("fn invalid(", (("Ok(Some(ExecOutcome::Invalid))", "Err(_)"),)),
    ("fn invalid(", (("Ok(Some(ExecOutcome::Invalid))", "Ok(None)"),)),
    ("fn invalid(", (("Ok(Some(ExecOutcome::Invalid))", "Ok(Some(_))"),)),
    ("fn invalid(", (("Ok(Some(ExecOutcome::Invalid))", "Ok(Some(ExecOutcome::Valid { .. }))"),)),
    ("fn invalid(", (("Ok(Some(ExecOutcome::Invalid))", "Ok(Some(ExecOutcome::Invalid)) | Err(_)"),)),
    ("fn invalid(", (
        ("executor.execute(candidate, &hash, false)", "executor.execute(candidate, &hash, false).ok().flatten()"),
        ("Ok(Some(ExecOutcome::Invalid))", "Some(ExecOutcome::Invalid)"),
    )),
    ("fn invalid(", (
        ("executor.execute(candidate, &hash, false)", "executor.execute(candidate, &hash, false).unwrap_or(Some(ExecOutcome::Invalid))"),
        ("Ok(Some(ExecOutcome::Invalid))", "Some(ExecOutcome::Invalid)"),
    )),
    ("fn invalid(", (("executor.execute(candidate, &hash, false)", "executor.execute(other, &hash, false)"),)),
    ("fn invalid(", (("executor.execute(candidate, &hash, false)", "executor.execute(candidate, &foreign_hash, false)"),)),
    ("fn invalid(", (("assert_eq!(u64::try_from(view.height()).unwrap(), chain.height());", "assert!(true);"),)),
    (KILL_TEST, (("Ok(Some(ExecOutcome::Valid { .. }))", "Err(_)"),)),
    (KILL_TEST, (("Ok(Some(ExecOutcome::Valid { .. }))", "Ok(None)"),)),
    (KILL_TEST, (("Ok(Some(ExecOutcome::Valid { .. }))", "Ok(Some(_))"),)),
    (KILL_TEST, (("Ok(Some(ExecOutcome::Valid { .. }))", "Ok(Some(ExecOutcome::Invalid))"),)),
    (KILL_TEST, (("Ok(Some(ExecOutcome::Valid { .. }))", "Ok(Some(ExecOutcome::Valid { .. })) | Err(_)"),)),
    (KILL_TEST, (
        (".execute(&requested_nothing, &hash, false)", ".execute(&requested_nothing, &hash, false).ok().flatten()"),
        ("Ok(Some(ExecOutcome::Valid { .. }))", "Some(ExecOutcome::Valid { .. })"),
    )),
    (KILL_TEST, ((".execute(&requested_nothing, &hash, false)", ".execute(&unrequested, &hash, false)"),)),
    (KILL_TEST, ((".execute(&requested_nothing, &hash, false)", ".execute(&requested_nothing, &foreign_hash, false)"),)),
    ("fn invalid(", (("matches!(outcome,", "matches!(foreign_outcome,"),)),
    ("fn invalid(", (("let outcome = executor.execute(candidate, &hash, false);",
                      "let outcome = Ok(Some(ExecOutcome::Invalid));"),)),
    (KILL_TEST, (("ninth.block().header().creation_time(),\n            )",
                 "foreign_time,\n            )"),)),
    (KILL_TEST, (("Some(genuine_pulse_at_next_height(&custody, &custody.chain)).as_ref()", "None"),)),
    (KILL_TEST, (("Some(genuine_pulse_at_next_height(&custody, &custody.chain)).as_ref()", "Some(genuine_pulse_at_next_height(&custody, &replay)).as_ref()"),)),
    (KILL_TEST, (("with_pulse.control_witness =", "foreign_header.control_witness ="),)),
    (KILL_TEST, (("control::encode(Some(genuine_pulse_at_next_height(&custody, &custody.chain)).as_ref())\n            .unwrap()", "control::encode(Some(genuine_pulse_at_next_height(&custody, &custody.chain)).as_ref())\n            .unwrap_or_else(|_| ControlWitness::empty())"),)),
    (KILL_TEST, (("        &unrequested,\n    );", "        &requested_nothing,\n    );"),)),
))
@pytest.mark.parametrize("retain_comment", (False, True))
def test_execution_result_guard_rejects_weakened_outcomes_and_witnesses(
    declaration: str, edits: tuple[tuple[str, str], ...], retain_comment: bool,
) -> None:
    """Errors, absence, foreign inputs and substituted witnesses cannot satisfy success/refusal assertions."""
    sources = _evidence_sources()
    path = guard.BEACON_EXECUTION_TESTS_PATH
    item = guard.rust_item(sources[path], declaration, path)
    changed = item
    for original, replacement in edits:
        assert changed.count(original) == 1
        changed = changed.replace(original, replacement, 1)
    if retain_comment:
        changed += "\n/* Original assertions are not live evidence:\n" + item + "\n*/"
    sources[path] = sources[path].replace(item, changed, 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        _check_evidence(sources)


def test_execution_result_guard_accepts_result_and_borrow_presentation_changes() -> None:
    """Comments and spacing preserve the required Ok/Some outcome and exact borrowed witness."""
    sources = _evidence_sources()
    path = guard.BEACON_EXECUTION_TESTS_PATH
    sources[path] = sources[path].replace("Ok(Some(ExecOutcome::Invalid))", "Ok ( /* execution completed */ Some ( ExecOutcome :: Invalid ) )")
    sources[path] = sources[path].replace("Ok(Some(ExecOutcome::Valid { .. }))", "Ok ( Some ( ExecOutcome :: Valid { /* fields retained by executor */ .. } ) )")
    sources[path] = sources[path].replace("&custody.chain)).as_ref()", "&custody.chain)) . /* same local option */ as_ref ( )")
    _check_evidence(sources)


@pytest.mark.parametrize("declaration", ("fn invalid(", KILL_TEST))
@pytest.mark.parametrize("wrapper", ("if false", "let unused = ||", "macro_rules! unused { () =>", "while false"))
def test_execution_result_guard_rejects_dormant_assertion_bodies(declaration: str, wrapper: str) -> None:
    """Whole-item pins refuse exact assertions moved into nonexecuted branches, closures or macros."""
    sources = _evidence_sources()
    path = guard.BEACON_EXECUTION_TESTS_PATH
    item = guard.rust_item(sources[path], declaration, path)
    opening = item.index("{")
    body = item[opening + 1:-1]
    closing = "}; }" if wrapper.startswith("macro_rules!") else "};"
    changed = item[:opening + 1] + wrapper + " {" + body + "\n" + closing + "\n}"
    sources[path] = sources[path].replace(item, changed, 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        _check_evidence(sources)


@pytest.mark.parametrize("declaration", ("fn invalid(", KILL_TEST))
@pytest.mark.parametrize("mode", ("nested", "foreign_impl", "macro", "raw_duplicate", "disabled", "qualifier"))
def test_execution_result_guard_rejects_nonoriginal_assertion_owners(declaration: str, mode: str) -> None:
    """An intact body is evidence only in its reviewed module-level owner and attributes."""
    sources = _evidence_sources()
    path = guard.BEACON_EXECUTION_TESTS_PATH
    item = guard.rust_item(sources[path], declaration, path)
    attributed = ("#[test]\n" if declaration == KILL_TEST else "") + item
    assert sources[path].count(attributed) == 1
    if mode == "nested":
        changed = "mod other {\n" + attributed + "\n}"
    elif mode == "foreign_impl":
        changed = "impl Other {\n" + attributed + "\n}"
    elif mode == "macro":
        changed = "macro_rules! unused { () => {\n" + attributed + "\n} }"
    elif mode == "raw_duplicate":
        changed = attributed.replace("fn ", "fn r#", 1) + "\n#[cfg(any())]\n" + attributed
    elif mode == "disabled":
        changed = "#[cfg(any())]\n" + attributed
    else:
        changed = attributed.replace("fn ", "unsafe fn ", 1)
    sources[path] = sources[path].replace(attributed, changed, 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        _check_evidence(sources)


def test_execution_result_guard_rejects_original_if_false_counterexample() -> None:
    """The independently found dormant invalid assertion is rejected even with every old token present."""
    sources = _evidence_sources()
    path = guard.BEACON_EXECUTION_TESTS_PATH
    assertion = """    assert!(
        matches!(outcome, Ok(Some(ExecOutcome::Invalid))),
        "pulse rejection must be semantic invalidity: {outcome:?}"
    );"""
    assert sources[path].count(assertion) == 1
    sources[path] = sources[path].replace(assertion, "if false {\n" + assertion + "\n}", 1)
    with pytest.raises(RuntimeError, match="Result-aware assertion owner changed its complete body"):
        _check_evidence(sources)


BEACON_FIELD = """    sumeragi_global_beacon_partial_signer:
        Option<Arc<dyn iroha_core::beacon::GlobalThresholdBeaconPartialSignerV1>>,
"""


BEACON_SETTER = """        with_sumeragi_global_beacon_partial_signer(
            signer: Arc<dyn iroha_core::beacon::GlobalThresholdBeaconPartialSignerV1>,
        ) => sumeragi_global_beacon_partial_signer;
"""


TLE_FIELD = """    parliament_tle_partial_release_signer:
        Option<Arc<dyn iroha_core::tle_release::TlePartialReleaseSignerV1>>,
"""


TLE_SETTER = """        with_parliament_tle_partial_release_signer(
            signer: Arc<dyn iroha_core::tle_release::TlePartialReleaseSignerV1>,
        ) => parliament_tle_partial_release_signer;
"""


@pytest.mark.parametrize("declaration,anchor,insertion", (
    ("pub struct IrohaRuntimeDeps {", BEACON_FIELD, TLE_FIELD),
    ("define_runtime_dep_setters_v1! {", BEACON_SETTER, TLE_SETTER),
))
def test_threshold_signer_readiness_rejects_the_retired_tle_field_and_setter(
    declaration: str, anchor: str, insertion: str,
) -> None:
    """The retired Parliament TLE signer dependency cannot return beside the beacon signer."""
    runtime_deps, daemon = _readiness_sources()
    body = guard.rust_item(runtime_deps, declaration, RUNTIME_DEPS_PATH)
    assert body.count(anchor) == 1
    changed = runtime_deps.replace(body, body.replace(anchor, anchor + insertion, 1), 1)
    with pytest.raises(RuntimeError, match="retired public Parliament identifier"):
        guard.require_threshold_signer_startup_readiness(changed, daemon)


@pytest.mark.parametrize("identifier", guard.RETIRED_TLE_DAEMON_IDENTIFIERS)
def test_threshold_signer_readiness_rejects_each_retired_tle_daemon_item(identifier: str) -> None:
    """Every retired daemon TLE item, under any live owner, fails; prose does not."""
    runtime_deps, daemon = _readiness_sources()
    guard.require_threshold_signer_startup_readiness(
        runtime_deps + f"\n// {identifier} was retired with the TLE signer.\n", daemon)
    with pytest.raises(RuntimeError, match="retired public Parliament identifier"):
        guard.require_threshold_signer_startup_readiness(
            runtime_deps + f"\nfn {identifier}() {{}}\n", daemon)


@pytest.mark.parametrize("path,identifier", (
    *(("crates/iroha_torii/src/lib.rs", identifier)
      for identifier in guard.RETIRED_TIMED_OVN_TORII_IDENTIFIERS),
    *(("crates/iroha_torii_shared/src/route_catalog.rs", identifier)
      for identifier in guard.RETIRED_TIMED_OVN_ROUTE_DESCRIPTORS),
))
def test_retired_named_public_items_stay_absent(
    path: str, identifier: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Retired public items remain absent alongside the current route owner checks."""
    original_read = guard.read
    changed = original_read(path) + f"\nfn {identifier}() {{}}\n"
    monkeypatch.setattr(guard, "read", lambda p: changed if p == path else original_read(p))
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_retired_parliament_release_exposure()


@pytest.mark.parametrize("declaration,field", (
    ("pub struct IrohaRuntimeDeps {", BEACON_FIELD),
    ("define_runtime_dep_setters_v1! {", BEACON_SETTER),
))
def test_threshold_signer_readiness_keeps_the_native_beacon_field_and_setter(
    declaration: str, field: str,
) -> None:
    """Retiring Parliament custody preserves the independent native beacon dependency."""
    runtime_deps, daemon = _readiness_sources()
    changed = _mutate_item(runtime_deps, RUNTIME_DEPS_PATH, declaration, field, "")
    with pytest.raises(RuntimeError, match=re.escape(RUNTIME_DEPS_PATH)):
        guard.require_threshold_signer_startup_readiness(changed, daemon)


@pytest.mark.parametrize("route", guard.RETIRED_TIMED_OVN_BALLOT_ROUTES)
@pytest.mark.parametrize("target", (
    "crates/iroha_torii/src/lib.rs", "crates/iroha_torii_shared/src/route_catalog.rs",
))
def test_reintroduced_release_route_path_is_rejected(
    route: str, target: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """No retired ballot route path may be served or catalogued again."""
    original_read = guard.read
    changed = original_read(target) + f'\nconst RETIRED_ROUTE: &str = "{route}";\n'
    monkeypatch.setattr(guard, "read", lambda path: changed if path == target else original_read(path))
    with pytest.raises(RuntimeError, match=re.escape(target)):
        guard.require_retired_parliament_release_exposure()


def test_retired_release_names_in_comments_are_not_items(monkeypatch: pytest.MonkeyPatch) -> None:
    """Prose naming a retired handler or descriptor is not a live item."""
    original_read = guard.read
    sources = {
        "crates/iroha_torii/src/lib.rs": original_read("crates/iroha_torii/src/lib.rs")
        + "\n// handler_gov_parliament_tle_partial_release was retired.\n",
        "crates/iroha_torii_shared/src/route_catalog.rs": original_read("crates/iroha_torii_shared/src/route_catalog.rs")
        + "\n/* GOV_PARLIAMENT_TLE_PARTIAL_RELEASE was retired. */\n",
    }
    monkeypatch.setattr(guard, "read", lambda path: sources[path] if path in sources else original_read(path))
    guard.require_retired_parliament_release_exposure()


@pytest.mark.parametrize("relative,identifier", [
    (relative, identifier)
    for relative, identifiers in guard.RETIRED_TLE_BROKER_SURFACES
    for identifier in identifiers
])
def test_reintroduced_daemon_tle_signer_item_fails_the_full_checker(
    relative: str, identifier: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """The retired broker, signer and wiring items stay absent through main()."""
    original_read = guard.read
    changed = original_read(relative) + f"\nfn {identifier}() {{}}\n"
    monkeypatch.setattr(guard, "read", lambda path: changed if path == relative else original_read(path))
    with pytest.raises(RuntimeError, match=re.escape(relative)):
        guard.main()


# N14 resumable migration barrier: retained World tail, suspension, exact progress.
N14_MIGRATION_PATH = "crates/iroha_core/src/runtime/migration.rs"
N14_SCRATCH_PATH = "crates/iroha_core/src/runtime/migration/scratch.rs"
N14_STORAGE_PATH = "crates/iroha_core/src/runtime/migration/storage.rs"
N14_FROZEN_PATH = "crates/iroha_core/src/state/block_field/frozen.rs"
N14_SUSPENDED_PATH = "crates/iroha_core/src/state/block_field/suspended.rs"
N14_TRY_PUBLISH = "    pub(crate) fn try_publish_with_queue_fees("
N14_RESUME = "        if original.world_suspended {"
N14_CLEANUP = "                        if original.world_suspended && !original.irreversible {"
N14_BARRIER = "            if let Err(error) =\n                crate::runtime::migration::resume_barrier("
N14_NON_WORLD = "            if !*non_world_frozen {"
N14_ACCUMULATOR = "            if !crate::runtime::keyed_state::selected(world.runtime_selection.get()) {"
N14_RESUME_FN = "pub(crate) fn resume_barrier("
N14_CENSUS_FN = "pub(super) fn barrier_census("
N14_TABLE_BARRIER_FN = guard.N14_TABLE_BARRIER_FN
N14_CALLBACK = """migration.code.barrier(
                world,
                held.cursor(entry),
                matches!(entry.status, MigrationStatusV1::Complete(_)),
            )"""
N14_WORLD_TRANSITIONS = "    fn apply_block_start_world_transitions<E: std::fmt::Debug>("
N14_WORLD_CALL = "        Self::apply_block_start_world_transitions(&mut sb, now_h, current_slot)?;\n"
N14_CLEANUP_REFUSAL = "a suspended original must recover every partial reacquisition before its notices"
N14_RETRY_REFUSAL = "only reviewed local refusals of a reversible original may retry"
N14_RESUME_REFUSAL = "a suspended original must reacquire its exact World before any other step"
N14_BARRIER_REFUSAL = "only a local barrier refusal may suspend the retained World tail before its freeze"
N14_OWNER_REFUSAL = "N14 barrier owner"
N14_MARKER_REFUSAL = "N14 marker"
N14_PROGRESS_REFUSAL = "barrier progress must advance only after each migration completes"
N14_CENSUS_REFUSAL = "the barrier census must skip exactly the completed prefix"
N14_CHILD_REFUSAL = "a refused barrier callback must discard its successor child"
N14_FROZEN_REFUSAL = "frozen retirement must also retire suspension notices"
N14_SLOT_REFUSAL = "suspension notices must stay in their original slots until retirement"
N14_TAIL_REFUSAL = "start phases must propagate world-transition refusals after Parliament"
N14_STAGES_REFUSAL = "start phases must keep migration refusals local and typed before governance referenda"


def _n14_mutate(source: str, path: str, scope: str | None, original: str, replacement: str,
                decoy: str = "") -> str:
    """Replace one exact statement in one live owner, optionally leaving a commented copy."""
    body = source if scope is None else guard.rust_item(source, scope, path)
    assert source.count(body) == 1 and body.count(original) == 1, (path, scope, original)
    changed = source.replace(
        body, body.replace(original, decoy.format(original=original) + replacement, 1), 1)
    assert changed != source
    return changed


def test_n14_barrier_suspension_baseline_and_connection() -> None:
    """The reviewed N14 source passes, and both production gates reach the new checks."""
    guard.require_publication_barrier_suspension(guard.read(PUBLICATION_PATH))
    guard.require_block_start_phase_call_order(guard.read(STATE_PATH))
    for owner, check in (
        (guard.require_parliament_commit_publication, "require_publication_barrier_suspension"),
        (guard.require_block_start_phase_call_order, "require_block_start_world_transition_refusals"),
    ):
        body = ast.parse(inspect.getsource(owner))
        calls = [node.func.id for node in ast.walk(body)
                 if isinstance(node, ast.Call) and isinstance(node.func, ast.Name)]
        assert calls.count(check) == 1


def test_n14_reviewed_owner_pins_are_bound() -> None:
    """Both whole-owner pins are real digests of the reviewed sources, never the sentinel."""
    for digest in (guard.ORIGINAL_PUBLICATION_OWNER_DIGEST, guard.BLOCK_START_CONSTRUCTOR_DIGEST):
        assert re.fullmatch(r"[0-9a-f]{64}", digest) and digest != "0" * 64
    state = guard.read(STATE_PATH)
    guard.require_parliament_commit_publication(state)
    guard.require_block_start_phase_call_order(state)


N14_PUBLICATION_MUTATIONS = (
    # Suspended cleanup recovers every partial reacquisition before any notice.
    pytest.param(N14_CLEANUP, "                            fields.world.recover_resumption();\n", "",
                 N14_CLEANUP_REFUSAL, id="cleanup_without_recovery"),
    pytest.param(N14_CLEANUP,
                 "fields.world.recover_resumption();\n"
                 "                            fields.world.retire_suspension_cleanup();",
                 "fields.world.retire_suspension_cleanup();\n"
                 "                            fields.world.recover_resumption();",
                 N14_CLEANUP_REFUSAL, id="cleanup_notices_before_recovery"),
    pytest.param(N14_CLEANUP, "                            fields.transactions.retire_frozen_cleanup();\n", "",
                 N14_CLEANUP_REFUSAL, id="cleanup_loses_membership_notice"),
    pytest.param(N14_CLEANUP, "if original.world_suspended && !original.irreversible {",
                 "if original.world_suspended {", N14_CLEANUP_REFUSAL, id="cleanup_after_irreversible"),
    pytest.param(N14_CLEANUP, "let fields = self.fields.as_mut()", "let fields = other.fields.as_mut()",
                 N14_CLEANUP_REFUSAL, id="cleanup_foreign_fields"),
    # Retry eligibility: reversible original and the same reviewed World refusals.
    pytest.param(N14_TRY_PUBLISH, "| mv::storage::AdmittedStorageError::Allocator { .. }\n",
                 "| mv::storage::AdmittedStorageError::Allocator { .. }\n"
                 "| mv::storage::AdmittedStorageError::Planning(_)\n",
                 N14_RETRY_REFUSAL, id="retry_permanent_planning"),
    pytest.param(N14_TRY_PUBLISH, "mv::storage::AdmittedStorageError::Busy { .. }\n",
                 "mv::storage::AdmittedStorageError::Poisoned { .. }\n",
                 N14_RETRY_REFUSAL, id="retry_poisoned_writer"),
    pytest.param(N14_TRY_PUBLISH, "(original.fields_frozen || original.world_suspended)",
                 "original.fields_frozen", N14_RETRY_REFUSAL, id="retry_drops_suspended_original"),
    pytest.param(N14_TRY_PUBLISH, "\n                    && !original.irreversible\n", "\n",
                 N14_RETRY_REFUSAL, id="retry_after_irreversible"),
    # Resumption: commit fence, exact even predecessor generation, original target.
    pytest.param(N14_RESUME, "            let _commit = original.commit_fence.lock();\n", "",
                 N14_RESUME_REFUSAL, id="resume_without_commit_fence"),
    pytest.param(N14_RESUME, "original.predecessor_generation != Some(generation)", "false",
                 N14_RESUME_REFUSAL, id="resume_changed_predecessor"),
    pytest.param(N14_RESUME, "!generation.is_multiple_of(2) || ", "",
                 N14_RESUME_REFUSAL, id="resume_during_publication"),
    pytest.param(N14_RESUME, "&fields.state_ref.world", "&other_state.world",
                 N14_RESUME_REFUSAL, id="resume_foreign_target"),
    pytest.param(N14_RESUME, ".map_err(original_preparation_error)?;", ".ok();",
                 N14_RESUME_REFUSAL, id="resume_swallows_refusal"),
    pytest.param(N14_RESUME,
                 "            fields.world.finish_resumption();\n            original.world_suspended = false;\n",
                 "            original.world_suspended = false;\n            fields.world.finish_resumption();\n",
                 N14_RESUME_REFUSAL, id="resume_clears_before_completion"),
    pytest.param(N14_RESUME, "            fields.world.finish_resumption();\n", "",
                 N14_RESUME_REFUSAL, id="resume_without_completion"),
    pytest.param(N14_RESUME, "            original.world_suspended = false;\n", "",
                 N14_RESUME_REFUSAL, id="resume_retains_suspension"),
    pytest.param(N14_RESUME, N14_RESUME, "        if original.world_suspended && false {",
                 N14_RESUME_REFUSAL, id="resume_disabled"),
    pytest.param(None, "            world_suspended,\n            barrier_progress,\n",
                 "            world_suspended: barrier_suspended,\n            barrier_progress,\n",
                 N14_RESUME_REFUSAL, id="resume_renamed_binding"),
    # Only a local barrier refusal suspends; the cause and progress stay original.
    pytest.param(N14_BARRIER, "                    _ => false,\n", "                    _ => true,\n",
                 N14_BARRIER_REFUSAL, id="barrier_rejection_suspends"),
    pytest.param(N14_BARRIER, "                            | mv::storage::AdmittedStorageError::Allocator { .. },\n",
                 "                            | mv::storage::AdmittedStorageError::Allocator { .. }\n"
                 "                            | mv::storage::AdmittedStorageError::Planning(_),\n",
                 N14_BARRIER_REFUSAL, id="barrier_planning_suspends"),
    pytest.param(N14_BARRIER, "                if retryable {\n", "                if true {\n",
                 N14_BARRIER_REFUSAL, id="barrier_always_suspends"),
    pytest.param(N14_BARRIER, "                    *world_suspended = true;\n", "",
                 N14_BARRIER_REFUSAL, id="barrier_suspension_unmarked"),
    pytest.param(N14_BARRIER,
                 "                    world.begin_suspension();\n                    world.finish_suspension();\n"
                 "                    *world_suspended = true;\n",
                 "                    *world_suspended = true;\n                    world.begin_suspension();\n"
                 "                    world.finish_suspension();\n",
                 N14_BARRIER_REFUSAL, id="barrier_marks_before_suspension"),
    pytest.param(N14_BARRIER, ") => TransactionsBlockError::ExecutionDeferred(original),",
                 ") => TransactionsBlockError::WorldCommitPreparation,",
                 N14_BARRIER_REFUSAL, id="barrier_deferral_becomes_rejection"),
    pytest.param(N14_BARRIER, "TransactionsBlockError::LocalStateStorage(original)",
                 "TransactionsBlockError::WorldCommitPreparation",
                 N14_BARRIER_REFUSAL, id="barrier_loses_storage_cause"),
    pytest.param(N14_BARRIER, "                return Err(match error {", "                drop(match error {",
                 N14_BARRIER_REFUSAL, id="barrier_swallows_refusal"),
    pytest.param(None, "resume_barrier(world, block_height, barrier_progress)",
                 "resume_barrier(world, block_height, &mut Default::default())",
                 N14_BARRIER_REFUSAL, id="barrier_fresh_progress"),
    pytest.param(None, "crate::runtime::migration::resume_barrier(world, block_height, barrier_progress)",
                 "crate::runtime::migration::barrier(world, block_height)",
                 N14_BARRIER_REFUSAL, id="barrier_restarts_every_migration"),
    pytest.param(None, "            if !*non_world_frozen {", "            if true {",
                 N14_BARRIER_REFUSAL, id="non_world_refreezes_on_retry"),
    pytest.param(None, "                *non_world_frozen = true;\n", "",
                 N14_BARRIER_REFUSAL, id="non_world_freeze_unmarked"),
    pytest.param(None, "            world.begin_freeze();\n            world.finish_freeze();\n            *fields_frozen = true;\n",
                 "            world.begin_suspension();\n            world.finish_suspension();\n"
                 "            world.begin_freeze();\n            world.finish_freeze();\n            *fields_frozen = true;\n",
                 N14_BARRIER_REFUSAL, id="second_suspension_site"),
    # The tail observer stays test-only; markers keep only their reviewed owners.
    pytest.param(None, "            #[cfg(test)]\n            migration_tests::observe_tail();\n",
                 "            migration_tests::observe_tail();\n",
                 N14_OWNER_REFUSAL, id="tail_observer_in_production"),
    pytest.param(None, "            world_suspended: false,\n", "            world_suspended: true,\n",
                 N14_MARKER_REFUSAL, id="constructed_suspended"),
    pytest.param(None, "        let this = self;\n",
                 "        let this = self;\n        *barrier_progress = Default::default();\n",
                 N14_MARKER_REFUSAL, id="progress_reset_on_retry"),
    pytest.param(None, "        let this = self;\n",
                 "        let this = self;\n        *non_world_frozen = false;\n",
                 N14_MARKER_REFUSAL, id="non_world_freeze_reset"),
    pytest.param(None, "        let terminal = original.poisoned || original.published;\n",
                 "        original.world_suspended = false;\n"
                 "        let terminal = original.poisoned || original.published;\n",
                 N14_MARKER_REFUSAL, id="suspension_forgotten_after_attempt"),
)


@pytest.mark.parametrize("scope,original,replacement,message", N14_PUBLICATION_MUTATIONS)
@pytest.mark.parametrize("decoy", ("", "/* {original} */"))
def test_n14_publication_rejects_lost_suspension_custody(
    scope: str | None, original: str, replacement: str, message: str, decoy: str,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Every new suspension, retry and progress owner is explicit; a comment is no owner."""
    state = guard.read(STATE_PATH)
    publication = guard.read(PUBLICATION_PATH)
    guard.require_publication_barrier_suspension(publication)
    changed = _n14_mutate(publication, PUBLICATION_PATH, scope, original, replacement, decoy)
    with pytest.raises(RuntimeError, match=re.escape(f"{PUBLICATION_PATH}: {message}")):
        guard.require_publication_barrier_suspension(changed)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda path:
                        changed if path == PUBLICATION_PATH else original_read(path))
    with pytest.raises(RuntimeError, match=re.escape(PUBLICATION_PATH)):
        guard.require_parliament_commit_publication(state)


@pytest.mark.parametrize("moved,anchor,message", (
    pytest.param(N14_RESUME, "        let this = self;\n", N14_RESUME_REFUSAL, id="resume_after_destructure"),
    pytest.param(N14_NON_WORLD, "            // Only the barrier's exact completed prefix",
                 N14_BARRIER_REFUSAL, id="non_world_freeze_after_barrier"),
    pytest.param(N14_ACCUMULATOR, "            if let Err(error) =\n",
                 N14_BARRIER_REFUSAL, id="accumulator_before_barrier"),
    pytest.param("            *world_effects = Some(effects);\n", "            world.begin_freeze();\n",
                 N14_BARRIER_REFUSAL, id="tail_retained_after_barrier"),
))
def test_n14_publication_rejects_reordered_retained_stages(
    moved: str, anchor: str, message: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Intact statements cannot move across the barrier, freeze or resumption boundary."""
    state = guard.read(STATE_PATH)
    publication = guard.read(PUBLICATION_PATH)
    block = moved if moved.endswith("\n") else guard.rust_item(publication, moved, PUBLICATION_PATH) + "\n"
    assert publication.count(block) == 1 and publication.count(anchor) == 1
    changed = publication.replace(block, "", 1).replace(anchor, block + anchor, 1)
    assert changed != publication
    with pytest.raises(RuntimeError, match=re.escape(f"{PUBLICATION_PATH}: {message}")):
        guard.require_publication_barrier_suspension(changed)
    original_read = guard.read
    monkeypatch.setattr(guard, "read", lambda path:
                        changed if path == PUBLICATION_PATH else original_read(path))
    with pytest.raises(RuntimeError, match=re.escape(PUBLICATION_PATH)):
        guard.require_parliament_commit_publication(state)


N14_ENGINE_MUTATIONS = (
    pytest.param(N14_MIGRATION_PATH, N14_RESUME_FN, "        if entry.barrier_holds {\n",
                 "        progress.completed_through = Some(id);\n        if entry.barrier_holds {\n",
                 N14_PROGRESS_REFUSAL, id="progress_before_callback"),
    pytest.param(N14_MIGRATION_PATH, N14_RESUME_FN,
                 "scratch::barrier_census(world, progress.completed_through)?",
                 "scratch::barrier_census(world, None)?", N14_PROGRESS_REFUSAL, id="census_restarts"),
    pytest.param(N14_MIGRATION_PATH, N14_RESUME_FN, N14_CALLBACK + "?;",
                 "let _ = " + N14_CALLBACK + ";",
                 N14_PROGRESS_REFUSAL, id="callback_refusal_swallowed"),
    pytest.param(N14_MIGRATION_PATH, N14_RESUME_FN,
                 "matches!(entry.status, MigrationStatusV1::Complete(_))", "false",
                 N14_PROGRESS_REFUSAL, id="completed_copy_treated_as_partial"),
    pytest.param(N14_MIGRATION_PATH, None, "    completed_through: Option<DefinitionId>,\n}",
                 "    pub(crate) completed_through: Option<DefinitionId>,\n}",
                 N14_PROGRESS_REFUSAL, id="progress_supplied_by_caller"),
    pytest.param(N14_SCRATCH_PATH, N14_CENSUS_FN, "**id > done", "**id >= done",
                 N14_CENSUS_REFUSAL, id="census_repeats_completed"),
    pytest.param(N14_SCRATCH_PATH, N14_CENSUS_FN,
                 "            completed_through.is_none_or(|done| **id > done)\n                && ", "            ",
                 N14_CENSUS_REFUSAL, id="census_ignores_progress"),
    pytest.param(N14_STORAGE_PATH, N14_TABLE_BARRIER_FN, "        child.apply();\n", "",
                 N14_CHILD_REFUSAL, id="successful_mirror_discarded"),
    pytest.param(N14_STORAGE_PATH, N14_TABLE_BARRIER_FN, "                    storage: &mut child,\n",
                 "                    storage: successor,\n", N14_CHILD_REFUSAL, id="mirror_outside_child"),
    pytest.param(N14_STORAGE_PATH, N14_TABLE_BARRIER_FN, "source.touched_entries().len()", "source.len()",
                 N14_CHILD_REFUSAL, id="mirror_exceeds_journal_budget"),
    pytest.param(N14_STORAGE_PATH, N14_TABLE_BARRIER_FN, "remaining != 0 || ", "",
                 N14_CHILD_REFUSAL, id="mirror_skips_touched_rows"),
    pytest.param(N14_STORAGE_PATH, N14_TABLE_BARRIER_FN, " || child.len() != source.len()", "",
                 N14_CHILD_REFUSAL, id="mirror_ignores_successor_length"),
    pytest.param(N14_STORAGE_PATH, N14_TABLE_BARRIER_FN,
                 "mv::storage::AdmittedStorageError::Planning(original)",
                 "mv::storage::AdmittedStorageError::Allocation(original.into())",
                 N14_CHILD_REFUSAL, id="planning_becomes_retryable"),
    pytest.param(N14_FROZEN_PATH, "    pub(crate) fn retire_frozen_cleanup(&mut self) {",
                 "        self.retire_suspension_cleanup();\n", "",
                 N14_FROZEN_REFUSAL, id="frozen_retains_resumption_notices"),
    pytest.param(N14_SUSPENDED_PATH, "    pub(crate) fn finish_suspension(&mut self) {",
                 "        self.suspension_cleanup = cleanup;\n", "        drop(cleanup);\n",
                 N14_SLOT_REFUSAL, id="suspension_notifies_inside_attempt"),
    pytest.param(N14_SUSPENDED_PATH, "    pub(crate) fn finish_resumption(&mut self) {",
                 "        self.resumption_cleanup = Some(slot);\n", "        drop(slot);\n",
                 N14_SLOT_REFUSAL, id="resumption_notifies_inside_attempt"),
    pytest.param(N14_SUSPENDED_PATH, "    pub(crate) fn recover_resumption(&mut self) {",
                 "        self.resumption_cleanup = Some(slot);\n", "        drop(slot);\n",
                 N14_SLOT_REFUSAL, id="recovery_notifies_before_siblings"),
    pytest.param(N14_SUSPENDED_PATH, "    pub(crate) fn retire_suspension_cleanup(&mut self) {",
                 "        assert!(matches!(\n            self.phase,\n"
                 "            Some(Phase::Suspended(_) | Phase::Frozen(_) | Phase::Reading(_))\n        ));\n",
                 "", N14_SLOT_REFUSAL, id="notices_retire_with_live_writer"),
)


@pytest.mark.parametrize("path,scope,original,replacement,message", N14_ENGINE_MUTATIONS)
@pytest.mark.parametrize("decoy", ("", "/* {original} */"))
def test_n14_barrier_engine_rejects_repeated_or_lost_effects(
    path: str, scope: str | None, original: str, replacement: str, message: str, decoy: str,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Completed barrier effects apply once, refused callbacks roll back, notices wait."""
    original_read = guard.read
    publication = original_read(PUBLICATION_PATH)
    guard.require_publication_barrier_suspension(publication)
    changed = _n14_mutate(original_read(path), path, scope, original, replacement, decoy)
    monkeypatch.setattr(guard, "read", lambda requested:
                        changed if requested == path else original_read(requested))
    with pytest.raises(RuntimeError, match=re.escape(f"{path}: {message}")):
        guard.require_publication_barrier_suspension(publication)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        guard.require_parliament_commit_publication(original_read(STATE_PATH))


N14_START_MUTATIONS = (
    pytest.param(START_CONSTRUCTOR, N14_WORLD_CALL, N14_WORLD_CALL.replace("?;", ".ok();"),
                 N14_TAIL_REFUSAL, id="world_transitions_swallowed"),
    pytest.param(START_CONSTRUCTOR, N14_WORLD_CALL, "        if false {\n    " + N14_WORLD_CALL + "        }\n",
                 N14_TAIL_REFUSAL, id="world_transitions_disabled"),
    pytest.param(START_CONSTRUCTOR, N14_WORLD_CALL, "", N14_TAIL_REFUSAL, id="world_transitions_missing"),
    pytest.param(START_CONSTRUCTOR, N14_WORLD_CALL, N14_WORLD_CALL.replace("&mut sb", "&mut other"),
                 N14_TAIL_REFUSAL, id="world_transitions_foreign_block"),
    pytest.param(START_CONSTRUCTOR, N14_WORLD_CALL, N14_WORLD_CALL + N14_WORLD_CALL,
                 N14_TAIL_REFUSAL, id="world_transitions_repeated"),
    pytest.param(N14_WORLD_TRANSITIONS, ") => StateBlockStartError::ExecutionDeferred(original),",
                 ") => StateBlockStartError::Policy(String::new()),",
                 N14_STAGES_REFUSAL, id="migration_deferral_becomes_verdict"),
    pytest.param(N14_WORLD_TRANSITIONS, "StateBlockStartError::Storage(original)\n",
                 "StateBlockStartError::Policy(original.to_string())\n",
                 N14_STAGES_REFUSAL, id="migration_storage_becomes_verdict"),
    pytest.param(N14_WORLD_TRANSITIONS,
                 "            )?;\n            wtx = sb.world.try_transaction_with_axt_lane_map(",
                 "            ).ok();\n            wtx = sb.world.try_transaction_with_axt_lane_map(",
                 N14_STAGES_REFUSAL, id="migration_refusal_swallowed"),
    pytest.param(N14_WORLD_TRANSITIONS, ") -> Result<(), StateBlockStartError<E>> {",
                 ") -> Result<(), StateStorageAdmissionError> {",
                 N14_STAGES_REFUSAL, id="transition_error_retyped"),
)


@pytest.mark.parametrize("scope,original,replacement,message", N14_START_MUTATIONS)
@pytest.mark.parametrize("decoy", ("", "/* {original} */"))
def test_n14_block_start_keeps_world_transition_refusals_after_parliament(
    scope: str, original: str, replacement: str, message: str, decoy: str,
) -> None:
    """The callee-owned start error keeps migration refusals local, typed and post-Parliament."""
    source = guard.read(STATE_PATH)
    guard.require_block_start_phase_call_order(source)
    changed = _n14_mutate(source, STATE_PATH, scope, original, replacement, decoy)
    with pytest.raises(RuntimeError, match=re.escape(f"{STATE_PATH}: {message}")):
        guard.require_block_start_phase_call_order(changed)


def test_n14_world_transitions_cannot_move_before_parliament() -> None:
    """Moving the intact call ahead of the positioned Parliament pass is refused."""
    source = guard.read(STATE_PATH)
    anchor = "        governance_start::run(&mut sb, |sb| {\n"
    assert source.count(N14_WORLD_CALL) == 1 and source.count(anchor) == 1
    changed = source.replace(N14_WORLD_CALL, "", 1).replace(anchor, N14_WORLD_CALL + anchor, 1)
    with pytest.raises(RuntimeError, match=re.escape(f"{STATE_PATH}: start phases")):
        guard.require_block_start_phase_call_order(changed)


@pytest.mark.parametrize("path,original,replacement", (
    pytest.param(PUBLICATION_PATH, "            let _commit = original.commit_fence.lock();\n",
                 "            // The commit fence precedes every reacquisition.\n"
                 "            let _commit =\n                original.commit_fence.lock();\n", id="resume_layout"),
    pytest.param(PUBLICATION_PATH, "                    world.begin_suspension();\n",
                 "                    /* install every inert slot */ world.begin_suspension();\n",
                 id="suspension_comment"),
    pytest.param(N14_MIGRATION_PATH, "        progress.completed_through = Some(id);\n    }\n    Ok(())",
                 "        // Only a completed migration advances the cursor.\n"
                 "        progress.completed_through = Some(id);\n    }\n    Ok(())", id="progress_comment"),
    pytest.param(STATE_PATH, N14_WORLD_CALL,
                 "        // World transitions follow the positioned Parliament pass.\n" + N14_WORLD_CALL,
                 id="start_comment"),
))
def test_n14_guard_accepts_comment_and_layout_changes(
    path: str, original: str, replacement: str, monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Only live tokens are owners: commentary and layout do not need a repin."""
    original_read = guard.read
    source = original_read(path)
    assert source.count(original) == 1
    changed = source.replace(original, replacement, 1)
    monkeypatch.setattr(guard, "read", lambda requested:
                        changed if requested == path else original_read(requested))
    if path == STATE_PATH:
        guard.require_block_start_phase_call_order(changed)
    else:
        guard.require_parliament_commit_publication(original_read(STATE_PATH))


@pytest.mark.parametrize("original,replacement", (
    (
        """        if let Err(error) = state_access.check_runtime_payload(checked.as_accepted()) {
            return Err(Self::refused(error, checked));
        }
""", "",
    ),
    (
        "Self::absent_authority_refusal(transaction, state_access.runtime_selection())",
        "None",
    ),
    (
        """instructions_allow_multisig_envelope_authority_with_selection(
                            instructions,
                            state_access.runtime_selection(),
                        )""",
        "instructions_allow_multisig_envelope_authority(instructions)",
    ),
    (
        "Self::enforce_manifest_quorum(&alias, authority_rules, &checked)",
        "Ok(())",
    ),
))
def test_queue_signed_proposal_gas_pins_merged_runtime_admission(
    original: str, replacement: str,
) -> None:
    """Payload, authority and quorum checks remain mandatory before gas quoting."""
    sources = [guard.read(path) for path in QUEUE_GAS_PATHS]
    guard.require_queue_signed_proposal_gas(*sources)
    item = guard.rust_item(sources[1], GAS_ADMISSION, QUEUE_GAS_PATHS[1])
    assert item.count(original) == 1
    sources[1] = sources[1].replace(item, item.replace(original, replacement, 1), 1)
    with pytest.raises(RuntimeError, match="signed proposal gas admission prefix changed"):
        guard.require_queue_signed_proposal_gas(*sources)


@pytest.mark.parametrize("expression,index", (
    ("proposal.instructions.iter()", 0),  # typed current-binding proposal
    ("proposal.instructions.iter()", 1),  # opaque multisig proposal
    ("instructions.iter()", 0), ("nested.iter()", 0),
    ("proved.overlay.iter()", 0), ("std::slice::from_ref(instruction)", 0),
))
def test_native_fee_boundary_requires_original_selection_in_every_recursive_call(
    expression: str, index: int,
) -> None:
    """Both proposal forms and all other traversals retain the committed selection."""
    sources = _fee_boundary_sources()
    _check_fee_boundary(sources)
    path = FEE_BOUNDARY_PATHS[1]
    declaration = "fn reject_opaque_committee_operations_with<'a, F>("
    body = guard.rust_item(sources[path], declaration, path)
    pattern = (r"reject_opaque_committee_operations_with\(\s*" + re.escape(expression)
               + r",\s*visited,\s*depth \+ 1,\s*resolve,\s*selection,\s*\)\?;")
    matches = list(re.finditer(pattern, body))
    assert len(matches) == (2 if expression == "proposal.instructions.iter()" else 1)
    match = matches[index]
    mutated = match.group().replace("selection,", "foreign_selection,")
    sources[path] = sources[path].replace(body, body[:match.start()] + mutated + body[match.end():], 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        _check_fee_boundary(sources)


@pytest.mark.parametrize("path,declaration,original", (
    (FEE_BOUNDARY_PATHS[1], "pub fn reject_opaque_instruction_authority<'a>(",
     "state_transaction.world.runtime_selection.get(),"),
    (FEE_BOUNDARY_PATHS[1], "fn reject_opaque_committee_operations_with<'a, F>(",
     "crate::tx::multisig_instruction_attempt(instruction, selection)"),
    (FEE_BOUNDARY_PATHS[6], "pub(crate) fn multisig_instruction_attempt(",
     "crate::runtime::ironwood::admission::multisig_instruction(instruction, selection)"),
))
def test_native_fee_boundary_requires_committed_selection_at_entry_and_decode(
    path: str, declaration: str, original: str,
) -> None:
    """The recursive owner receives State selection and uses it during multisig admission."""
    sources = _fee_boundary_sources()
    _check_fee_boundary(sources)
    body = guard.rust_item(sources[path], declaration, path)
    assert body.count(original) == 1
    sources[path] = sources[path].replace(body, body.replace(original, "foreign_selection,", 1), 1)
    with pytest.raises(RuntimeError, match=re.escape(path)):
        _check_fee_boundary(sources)
