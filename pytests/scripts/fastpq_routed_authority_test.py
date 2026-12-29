"""Regression checks for the original routed debit selectors and their Lean replay."""

import importlib
import os
from pathlib import Path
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


def test_initial_executor_checks_the_submitted_key(replay, tmp_path):
    """Compare the non-genesis gate before routing, with typed reads and no contract."""
    core = replay.ROOT / "crates/iroha_core/src"
    executor = (core / "executor.rs").read_text(encoding="utf-8")
    permissions = (core / "executor_initial_permission_authority.rs").read_text(encoding="utf-8")
    initial = replay.item(executor, "fn execute_initial_instruction(")
    parts = {
        "gate": replay.between(
            initial,
            "if !is_genesis\n            && let Some(transfer_asset) = extract_transfer_asset(instruction)",
            "let instruction_id = instruction.id();",
        ),
        "check": replay.item(permissions, "fn can_transfer_asset(") + "\n",
        "grants": replay.item(executor, "fn authority_has_permission(") + "\n",
        "direct": replay.item(executor, "fn authority_has_direct_permission(") + "\n",
    }
    # The host supplies the extracted transfer, contract absence and State records.
    # The four inserted fragments decide which keys to look up and in what order.
    host = r"""
//! Standalone fixture for the Initial executor's submitted transfer gate.
use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;

type AccountId = u8;
struct Asset;
struct Quantity;
struct Account;
struct ContractRuntimeExecutionContext;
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
struct State { world: World }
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
fn gate(actor: AccountId, instruction: &AssetId, direct: &[Permission], role: &[Permission])
    -> Result<(), ValidationFail>
{
    let state_transaction = State { world: World {
        direct: direct.iter().cloned().collect(),
        roles: BTreeMap::from([(5, Role { permissions: role.iter().cloned().collect() })]),
    }};
    let authority = &actor;
    let is_genesis = false;
    let contract_runtime_context = None;
    // @extract gate
    Ok(())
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
    replay.build_output(["rustc", "--edition=2024", "-Dwarnings", str(source), "-o", str(binary)])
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
