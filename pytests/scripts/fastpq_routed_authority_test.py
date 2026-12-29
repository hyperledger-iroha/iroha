"""Regression checks for the original routed debit selectors and their Lean replay."""

import importlib
import os
from pathlib import Path
import re
import subprocess

import pytest


@pytest.fixture(scope="module")
def replay():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_routed_authority")


@pytest.fixture(scope="module")
def probe(replay, tmp_path_factory):
    return replay.compile_probe(tmp_path_factory.mktemp("routed-probe"))


def test_unmodified_scope_and_authority_items(replay):
    parts = replay.pieces()
    template = (replay.TOOLS / "FastpqRoutedAuthority.rs").read_text(encoding="utf-8")
    source = replay.render(template, parts)
    assert len(parts) == 12
    for fragment in parts.values():
        assert source.count(fragment) == 1
    assert "pub(in crate::smartcontracts::isi)" in parts["check"]
    assert "fn authority_policy(" in parts["authorize"]
    assert "fn resolve_asset_scope_for_hint(" in parts["scope"]
    assert "fn resolve_numeric_asset_transfer_scope(" in parts["resolve"]
    select = parts["selection"]
    assert select.index("let (authorized_source, debit_user)") < select.index("let source_dataspace")
    assert select.index("let source_dataspace") < select.index("let resolved_source_id = match")
    assert select.count("ensure_user_numeric_asset_source_authority(") == 2
    assert "ensure_user_numeric_asset_source_authority(" in parts["final"]
    assert source.index(select) < source.index("state_transaction.post = true;")
    assert source.index("state_transaction.post = true;") < source.index(parts["final"])
    assert "// @extract" not in source


def test_ambiguous_or_missing_fragments_fail_closed(replay):
    good = "a\n  start\n  b\n  stop\n"
    assert replay.between(good, "start", "stop") == "  start\n  b\n"
    for broken in ("", good + good, good + "stop", good.replace("stop", "lost")):
        with pytest.raises(ValueError):
            replay.between(broken, "start", "stop")
    for template in ("", "// @extract y\n", "// @extract x\n// @extract x\n"):
        with pytest.raises(ValueError):
            replay.render(template, {"x": "statement"})


def _check_direct_transfer_route(replay, core, executor):
    """Follow an admitted typed instruction with no attachments through Initial.

    This checks source calls on the native transfer branch. A user-provided
    executor and a replacement handler have their own authorization rules.
    """
    def read(path):
        return (core / path).read_text(encoding="utf-8")

    def chain(source, name, *steps):
        body = " ".join(replay.item(source, name).split())
        for step in steps:
            assert step in body, (name, step)
            body = body.split(step, 1)[1]

    tx = read("tx.rs")
    chain(tx, "fn execute_signed_transaction_in_overlay(",
          "let signed = &crate::executor::ExecutionFeeInput::new(signed);",
          "Self::validate_transaction_with_runtime_executor(signed, state_transaction, ivm_cache)?;")
    chain(tx, "fn validate_transaction_with_runtime_executor(",
          "let authority = input.transaction().authority();",
          ".execute_transaction_with_fee_input(state_transaction, authority, input, ivm_cache)")
    chain(executor, "pub(crate) fn execute_transaction_with_fee_input(",
          "self.execute_transaction_body(state_transaction, authority, input, ivm_cache)")
    chain(read("executor/executable_source.rs"), "pub(super) fn original(",
          "Executable::Instructions(instructions) => Self::Instructions(instructions.as_ref())")
    carriers = read("runtime/generic_carriers/admission.rs")
    data_model = replay.ROOT / "crates/iroha_data_model/src/isi/mod.rs"
    chain(data_model.read_text(encoding="utf-8"), "pub fn as_opaque(",
          "self.as_any().downcast_ref::<OpaqueInstructionV1>()")
    chain(carriers, "pub(crate) fn original_candidate<'a>(",
          "let Executable::Instructions(instructions) = executable else { return Ok(None); };",
          "if instructions.len() != 1 { return Ok(None); }",
          "Ok(instructions[0].as_opaque().map(|_| &instructions[0]))")
    chain(carriers, "pub(crate) fn admit(",
          "let Some(instruction) = original_candidate(world.runtime_selection(), executable)",
          "else { return Ok(false); };")
    chain(executor, "fn execute_transaction_body(",
          "let transaction = input.transaction;",
          "let generic_carrier = crate::runtime::generic_carriers::admission::admit( "
          "&state_transaction.world, state_transaction.block_height(), transaction.instructions(), )",
          "if transaction.authority() != authority { return Err(",
          "let needs_native_custody = transaction.attachments().is_some_and(|attachments| { "
          "attachments.actions().iter().any(|action| { matches!( action.operation, "
          "iroha_data_model::transaction::signed_attachments::ActionOperationV1::NativeInstruction(_) ) }) });",
          "let mut attachment_custody = if needs_native_custody {", "} else { None };",
          "executable_source::Body::original(transaction.instructions())",
          "Self::Initial | Self::UserProvided(_), executable_source::Body::Instructions(instructions), ) => {",
          "if generic_carrier {", "} else { self.execute_metered_instructions( state_transaction, "
          "authority, input, instructions, fee_context, attachment_custody.as_mut(), )")
    chain(executor, "fn execute_metered_instructions(",
          "for (index, isi) in instructions.iter().enumerate() {",
          "if attachment_custody.is_some() {", "} else { self.execute_instruction(state_transaction, "
          "authority, isi) }", "result?;")
    args = "state_transaction, authority, instruction, profile, contract_runtime_context, "
    chain(executor, "fn execute_instruction_with_policy_context(",
          f"self.execute_instruction_within_lifecycle_origin( {args}attachment_invocation, swap_debit, )")
    chain(executor, "fn execute_instruction_within_lifecycle_origin(",
          f"Self::Initial => Self::execute_initial_instruction( {args}attachment_invocation, swap_debit, )")
    chain(executor, "fn extract_transfer_asset(",
          "if let Some(transfer) = instr_any.downcast_ref::<Transfer<Asset, Quantity, Account>>() { "
          "return Some(transfer.clone()); }")
    chain(read("executor/attachment_direct.rs"), "pub(super) fn apply_authorized_instruction(",
          "None => {}", "crate::smartcontracts::isi::execute_borrowed_instruction(instruction, authority, state)")
    isi = read("smartcontracts/isi/mod.rs")
    chain(isi, "pub(crate) fn execute_borrowed_instruction(",
          "native_handler(implementation, instruction) .and_then(|handler| "
          "handler(instruction, authority, state_transaction))")
    assert "dispatch_instruction::<Transfer<Asset, Quantity, Account>>," in isi
    chain(isi, "fn dispatch_instruction<T:", ".downcast_ref::<T>()",
          "isi.clone().execute(authority, state_transaction)")
    asset = read("smartcontracts/isi/asset.rs")
    chain(asset, "impl Execute for Transfer<Asset, Quantity, Account> {",
          "execute_user_numeric_asset_transfer( state_transaction, authority, self.source, "
          "self.destination, self.object, )")
    chain(asset, "pub(crate) fn execute_user_numeric_asset_transfer(",
          "execute_numeric_asset_movement( state_transaction, source_id, destination_id, amount, "
          'NumericAssetMovementAuthorization::transaction_user(authority, "asset transfer"), )')
    chain(asset, "fn transaction_user(", "debit: NumericMovementDebitAuthorization::ExactUser(authority.clone()),",
          "transcript_authority: authority.clone(),")
    chain(asset, "fn execute_numeric_asset_movement(",
          "PreparedNumericAssetMovement::prepare( state_transaction, source_id, destination_id, "
          "amount, authorization, )? .apply(state_transaction)")
    chain(asset, "impl PreparedNumericAssetMovement {",
          "PreparedNumericTransferPlan::prepare( state_transaction, &authorization.transcript_authority,",
          "self.apply_with_observability(state_transaction, true)",
          "state_transaction.apply_with_prepared_transfer_transcripts( &self.authorization.transcript_authority,",
          "self.plan.apply_in_place(state_transaction)")
    chain(asset, "impl PreparedNumericTransferPlan {", "fn apply_in_place(",
          ".apply_prechecked_numeric_asset_transfer_delta_exact( &self.source_id, &self.destination_id, "
          "&self.amount, &self.prechecked_delta, self.source_policy, )")


def _check_direct_fixture_mir(mir):
    """Check rustc's two original wrappers and the gate in the reduced test host."""
    def body(method):
        (match,) = re.findall(r"(?ms)^fn [^\n]+::" + method + r"\(.*?^\}", mir)
        return " ".join(match.split())

    runtime = "copy _1, copy _2, copy _3, copy _4, const InstructionExecutionProfile::Runtime"
    assert ("_5 = Option::<&ContractRuntimeExecutionContext>::None; "
            "_0 = Executor::execute_instruction_with_profile_and_contract_runtime_context("
            f"{runtime}, move _5)") in body("execute_instruction")
    context = body("execute_instruction_with_profile_and_contract_runtime_context")
    assert ("_7 = Option::<()>::None; _8 = Option::<SignedSwapDebit>::None; "
            f"_0 = Executor::execute_instruction_with_policy_context({runtime}, copy _6, move _7, move _8)") in context
    gate = body("execute_instruction_with_policy_context")
    (debit,) = re.findall(r"debug debit_authority => (_\d+);", gate)
    assert f"{debit} = copy _3;" in gate
    assert "extract_transfer_asset(copy _4)" in gate
    assert re.search(r"can_transfer_asset::<World>\(copy _\d+, copy _3, copy _6, copy _\d+\)", gate)
    assert re.search(rf"(_\d+) = copy {debit}; _0 = apply_authorized_instruction\("
                     r"copy _4, move \1, copy _2, copy _7\)", gate)


def test_initial_executor_checks_the_submitted_key(replay, tmp_path):
    """Compare the non-genesis gate before routing, with typed reads and no contract."""
    core = replay.ROOT / "crates/iroha_core/src"
    executor = (core / "executor.rs").read_text(encoding="utf-8")
    permissions = (core / "executor_initial_permission_authority.rs").read_text(encoding="utf-8")
    initial = replay.item(executor, "fn execute_initial_instruction(")
    _check_direct_transfer_route(replay, core, executor)
    # Direct instructions supply neither a contract context nor signed swap consent.
    direct = replay.item(executor, "pub fn execute_instruction_with_profile(")
    context = replay.item(executor, "fn execute_instruction_with_profile_and_contract_runtime_context(")
    assert "instruction, profile, None," in " ".join(direct.split())
    assert "profile, contract_runtime_context, None, None," in " ".join(context.split())
    assert "attachment_direct::apply_authorized_instruction( instruction, debit_authority," in (
        " ".join(initial.split())
    )
    parts = {
        "runtime": replay.item(executor, "pub fn execute_instruction(") + "\n",
        "context": context + "\n",
        "policy_signature": replay.between(
            "\n" + replay.item(executor, "fn execute_instruction_with_policy_context("),
            "fn execute_instruction_with_policy_context(",
            "let origin =",
        ),
        "apply": replay.between(
            initial, "attachment_direct::apply_authorized_instruction(", ".map_err(|err| {"
        ),
        "gate": replay.between(
            initial,
            "let transfer = extract_transfer_asset(instruction);",
            "let instruction_id = instruction.id();",
        ),
        "check": replay.item(permissions, "fn can_transfer_asset(") + "\n",
        "grants": replay.item(executor, "fn authority_has_permission(") + "\n",
        "direct": replay.item(executor, "fn authority_has_direct_permission(") + "\n",
    }
    # Compile the two direct wrappers unmodified. The host projects the lifecycle
    # checks to success, keeps their arguments and observes the application call.
    host = r"""
//! Standalone fixture for the Initial executor's submitted transfer gate.
use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;

type AccountId = u8;
struct Asset;
struct Quantity;
struct Account;
struct ContractRuntimeExecutionContext;
// Calling this observer would contradict the direct wrapper's absent swap debit.
struct SignedSwapDebit;
impl SignedSwapDebit {
    fn authorizes(
        self, _: &AccountId, _: Option<&ContractRuntimeExecutionContext>,
        _: &Transfer<Asset, Quantity, Account>,
    ) -> bool { panic!("unexpected signed swap") }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct AssetId(AccountId, u8, Option<u64>);
impl AssetId {
    fn account(&self) -> &AccountId { &self.0 }
    fn definition(&self) -> &u8 { &self.1 }
}
struct Transfer<S, V, D>(AssetId, PhantomData<(S, V, D)>);
impl<S, V, D> Transfer<S, V, D> {
    fn source(&self) -> &AssetId { &self.0 }
}
fn extract_transfer_asset(id: &AssetId) -> Option<Transfer<Asset, Quantity, Account>> {
    Some(Transfer(id.clone(), PhantomData))
}
fn valid_contract_runtime_subject(
    _: &impl WorldReadOnly, _: &AccountId, context: Option<&ContractRuntimeExecutionContext>,
) -> bool { context.is_none() }

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Permission { Holding(AssetId), Definition(u8) }
mod executor_permission {
    pub mod asset {
        use crate::{AssetId, Permission};
        pub struct CanTransferAsset { pub asset: AssetId }
        pub struct CanTransferAssetWithDefinition { pub asset_definition: u8 }
        impl From<CanTransferAsset> for Permission {
            fn from(p: CanTransferAsset) -> Self { Self::Holding(p.asset) }
        }
        impl From<CanTransferAssetWithDefinition> for Permission {
            fn from(p: CanTransferAssetWithDefinition) -> Self { Self::Definition(p.asset_definition) }
        }
    }
}
#[derive(Debug, PartialEq)]
enum InstructionExecutionError { Find(AccountId) }
#[derive(Debug, PartialEq)]
enum ValidationFail { NotPermitted(String), InstructionFailed(InstructionExecutionError) }
struct Role { permissions: BTreeSet<Permission> }
struct World { direct: BTreeSet<Permission>, roles: BTreeMap<u8, Role> }
struct State { world: World, applied: Option<(AccountId, AssetId)> }
type StateTransaction<'a, 'b> = State;
type InstructionBox = AssetId;
enum InstructionExecutionProfile { Runtime }
mod attachment_direct {
    use super::*;
    pub type AttachmentExecution<'a, 'b, 'c> = ();
    pub fn apply_authorized_instruction(
        instruction: &InstructionBox, authority: &AccountId, state: &mut State,
        attachment: Option<AttachmentExecution<'_, '_, '_>>,
    ) -> Result<(), ValidationFail> {
        assert!(attachment.is_none());
        assert!(state.applied.replace((*authority, instruction.clone())).is_none());
        Ok(())
    }
}
trait WorldReadOnly {
    fn account(&self, a: &AccountId) -> Result<(), AccountId>;
    fn account_contains_inherent_permission(&self, a: &AccountId, t: &Permission) -> bool;
    fn account_roles_iter(&self, a: &AccountId) -> impl Iterator<Item = &u8>;
    fn roles(&self) -> &BTreeMap<u8, Role>;
}
impl WorldReadOnly for World {
    fn account(&self, a: &AccountId) -> Result<(), AccountId> {
        assert_ne!(*a, 3, "owner must bypass permission reads");
        (*a == 1).then_some(()).ok_or(*a)
    }
    fn account_contains_inherent_permission(&self, a: &AccountId, t: &Permission) -> bool {
        assert_eq!(*a, 1);
        self.direct.contains(t)
    }
    fn account_roles_iter(&self, a: &AccountId) -> impl Iterator<Item = &u8> {
        assert_eq!(*a, 1);
        [4, 5].iter() // assigned role 4 has no stored record
    }
    fn roles(&self) -> &BTreeMap<u8, Role> { &self.roles }
}
// @extract check
// @extract grants
// @extract direct
struct Executor;
impl Executor {
    // @extract runtime
    // @extract context
    // @extract policy_signature
        assert!(matches!(profile, InstructionExecutionProfile::Runtime));
        assert!(contract_runtime_context.is_none() && swap_debit.is_none());
        let is_genesis = false;
        // @extract gate
        assert_eq!(debit_authority, authority);
        // @extract apply
    }
}
fn gate(actor: AccountId, instruction: &AssetId, direct: &[Permission], role: &[Permission])
    -> Result<(), ValidationFail>
{
    let mut state = State { applied: None, world: World {
        direct: direct.iter().cloned().collect(),
        roles: BTreeMap::from([(5, Role { permissions: role.iter().cloned().collect() })]),
    }};
    let result = Executor.execute_instruction(&mut state, &actor, instruction);
    assert_eq!(state.applied, result.is_ok().then(|| (actor, instruction.clone())));
    result
}
fn main() {
    use Permission::{Definition, Holding};
    let bare = AssetId(3, 7, None);
    let coordinator = AssetId(3, 7, Some(0));
    let routed = AssetId(3, 7, Some(7));
    let denied = || Err(ValidationFail::NotPermitted(
        "Can't transfer asset: source asset owner must sign the transaction".to_owned()));
    assert_eq!(gate(3, &bare, &[], &[]), Ok(()));
    assert_eq!(gate(1, &bare, &[], &[]), denied());
    assert_eq!(gate(2, &bare, &[], &[Definition(7)]),
        Err(ValidationFail::InstructionFailed(InstructionExecutionError::Find(2))));
    let both = [Holding(coordinator.clone()), Holding(routed.clone())];
    assert_eq!(gate(1, &bare, &both, &[Holding(bare.clone())]), Ok(()));
    for via_role in [false, true] {
        let check = |id: &AssetId, grants: &[Permission]| {
            if via_role { gate(1, id, &[], grants) } else { gate(1, id, grants, &[]) }
        };
        assert_eq!(check(&bare, &both), denied());
        assert_eq!(check(&coordinator, &both), Ok(()));
        assert_eq!(check(&routed, &both), Ok(()));
        assert_eq!(check(&coordinator, &[Holding(routed.clone())]), denied());
        assert_eq!(check(&routed, &[Holding(coordinator.clone())]), denied());
        assert_eq!(check(&bare, &[Holding(bare.clone())]), Ok(()));
        assert_eq!(check(&routed, &[Holding(bare.clone())]), denied());
        assert_eq!(check(&bare, &[Holding(AssetId(9, 7, None)), Definition(8)]), denied());
        for id in [&bare, &coordinator, &routed] {
            assert_eq!(check(id, &[Definition(7)]), Ok(()));
        }
    }
}
"""
    source = tmp_path / "initial.rs"
    source.write_text(replay.render(host, parts), encoding="utf-8")
    binary = tmp_path / "initial"
    replay.build_output(["rustc", "--edition=2024", "-Dwarnings", "--emit=link,mir",
                         str(source), "--out-dir", str(tmp_path)])
    _check_direct_fixture_mir((tmp_path / "initial.mir").read_text(encoding="utf-8"))
    subprocess.run([binary], check=True)


def test_matrix_and_whole_rust_replay(replay, probe):
    rows = replay.vectors()
    assert len(rows) == len(set(rows)) == 3519
    assert {r.entry for r in rows} == set(range(5))
    assert {r.requested for r in rows} == set(range(4))
    assert {r.first for r in rows} == {r.second for r in rows} == set(range(5))
    assert {r.pre_grant for r in rows} == {r.post_grant for r in rows} == set(range(11))
    assert {r.pre_custody for r in rows} == {r.post_custody for r in rows} == {0, 1}
    encoded = replay.encode(rows)
    assert all(len(line.split()) == 22 for line in encoded.splitlines())
    rust = subprocess.check_output([probe], input=encoded, text=True)
    assert replay.validate(rows, rust, rust) == (725, 2362)


def test_effective_user_scope_and_order(replay, probe):
    case = replay.Case
    # The typed debit principal is 1, the transcript signer is 2. The
    # requested source is bare. It resolves first to space 0, then 1.
    samples = [
        (case(), "3 1 1 0 1 2 0 0 0 0"),
        (case(entry=3), "3 2 1 0 2 2 0 0 0 0"),
        (case(entry=3, pre_grant=0, account=2), "3 2 1 0 2 2 0 0 0 0"),
        (case(account=1, pre_grant=0), "3 1 1 0 1 2 0 0 0 0"),
        (case(account=2, pre_grant=0), "0 1 1 0 0 0 0 0 0 0"),
        (case(account=1, pre_custody=1), "0 1 1 0 0 0 0 0 0 0"),
        (case(pre_grant=5), "0 1 1 0 1 2 0 0 0 0"),
        (case(pre_grant=6), "0 1 1 0 1 2 0 0 0 0"),
        (case(pre_grant=2, admit=2, second=4, post_grant=10), "4 1 1 0 1 2 0 1 3 1"),
        (case(admit=2, post_grant=0), "0 1 1 0 1 2 0 1 2 1"),
        (case(admit=2, post_custody=1), "0 1 1 0 1 2 0 1 2 1"),
        (case(second=0), "0 1 1 0 1 2 0 0 0 0"),
        (case(admit=2, post_route=0), "0 1 1 0 1 2 0 0 0 0"),
        (case(bilateral=1, requested=2, first=0, second=0), "3 1 2 0 1 2 1 0 0 0"),
        (case(bilateral=1, requested=2, partition=0), "0 1 2 0 0 0 0 0 0 0"),
        (case(entry=1, genesis=1, account=1), "3 0 0 0 0 0 0 0 0 0"),
        (case(entry=1, account=1), "0 0 0 0 0 0 0 0 0 0"),
        (case(entry=2, ambient=0, post_ambient=0), "0 0 0 0 0 0 0 0 0 0"),
        (case(entry=4, ambient=0, post_ambient=0), "3 0 0 0 0 0 0 0 0 0"),
        (case(common=0), "0 1 1 0 0 0 0 0 0 0"),
        (case(entry=3, common=0), "0 0 0 0 0 0 0 0 0 0"),
    ]
    rows, expected = zip(*samples, strict=True)
    rust = subprocess.check_output([probe], input=replay.encode(list(rows)), text=True)
    assert rust.splitlines() == list(expected)


def test_rejects_mismatched_or_malformed_observations(replay):
    rows = [replay.Case()]
    good = "3 1 1 0 1 2 0 0 0 0"
    assert replay.validate(rows, good, good) == (1, 2)
    for other in ("", good + "\n" + good, good.replace("3", "0")):
        with pytest.raises(ValueError):
            replay.validate(rows, good, other)
    with pytest.raises(ValueError):
        replay.validate([], "", "")
    for bad in ("", good + " 1", "3 0 0 0 0 0 0 0 0 0", good.replace("3", "2"),
                good.replace("3", "5"), good.replace("3", "-1"),
                good.replace("1 2 0", "2 2 0"), good.replace("1 1 0", "1 1 1"),
                good.replace("1 2 0", "0 2 0"), good.replace("1 1 0", "0 0 0")):
        with pytest.raises(ValueError):
            replay.validate(rows, bad, bad)


@pytest.mark.skipif(not os.environ.get("LEAN_PATH"), reason="requires compiled Lean replay modules")
def test_same_inputs_for_both_interpreters(replay, tmp_path):
    replay.compare(tmp_path)
    assert sorted(p.name for p in tmp_path.iterdir()) == [
        "routed-comparison.log", "routed-input.txt", "routed-lean.txt", "routed-rust.txt"]
    assert (tmp_path / "routed-input.txt").read_text() == replay.encode(replay.vectors())
    assert (tmp_path / "routed-rust.txt").read_bytes() == (tmp_path / "routed-lean.txt").read_bytes()
    assert "2362 ordered user checks" in (tmp_path / "routed-comparison.log").read_text()
