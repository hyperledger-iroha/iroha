"""Replay ordinary numeric source authorization over typed fixture worlds."""

import importlib
from itertools import product
from pathlib import Path
import shutil
import subprocess

import pytest


ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"

# The doubles supply identities, lookup results and the private-fee flag.
# The two predicates and all their branches come from the Rust handler.
RUST = r"""
//! Fixture worlds for the ordinary numeric debit checks.
use std::collections::BTreeMap;
type AccountId = u32;
#[derive(Clone, PartialEq)]
pub struct AssetId(u32, u32, Option<u64>);
impl AssetId {
    fn account(&self) -> &u32 { &self.0 }
    fn definition(&self) -> &u32 { &self.1 }
}
impl std::fmt::Display for AssetId {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}/{}/{:?}", self.0, self.1, self.2)
    }
}
#[derive(PartialEq)]
pub enum Permission {
    CanTransferAsset { asset: AssetId },
    CanTransferAssetWithDefinition { asset_definition: u32 },
    Other,
}
mod iroha_executor_data_model {
    pub mod permission { pub mod asset {
        pub use crate::Permission::{CanTransferAsset, CanTransferAssetWithDefinition};
    }}
}
enum InstructionExecutionError { InvariantViolation(String) }
type Error = InstructionExecutionError;
struct Policy { sponsor_vault_custody_account_id: u32, fee_asset_id: u32 }
struct Parameters(Option<Policy>);
impl Parameters {
    fn get_before_block(&self) -> &Self { self }
    fn get(&self) -> &Self { panic!("a debit must not read the current credit policy") }
    fn root_fees(&self) -> Option<&Policy> { self.0.as_ref() }
}
struct Role<'a>(&'a [Permission]);
impl Role<'_> {
    fn permissions(&self) -> impl Iterator<Item = &Permission> { self.0.iter() }
}
struct WorldTransaction<'a, 'b> {
    parameters: Parameters,
    private: bool,
    actor: AccountId,
    direct: Option<&'a [Permission]>,
    assigned: bool,
    roles: BTreeMap<u32, Role<'b>>,
}
impl WorldTransaction<'_, '_> {
    fn account_permissions_iter(&self, actor: &AccountId) -> Result<&[Permission], ()> {
        assert_eq!(self.actor, *actor);
        self.direct.ok_or(())
    }
    fn account_roles_iter(&self, actor: &AccountId) -> impl Iterator<Item = &u32> {
        assert_eq!(self.actor, *actor);
        [0, 1].iter().take(if self.assigned { 2 } else { 0 })
    }
}
struct StateTransaction<'a, 'b> { world: WorldTransaction<'a, 'b> }
mod executor { pub mod root_fees {
    pub fn private_sponsorship_enabled(w: &crate::WorldTransaction<'_, '_>) -> bool { w.private }
}}
mod runtime { pub mod catalog { pub mod private_sponsorship {
    pub fn custody_protected(_: &crate::WorldTransaction<'_, '_>) -> bool {
        panic!("a debit must not use the credit guard")
    }
}}}
mod smartcontracts { pub mod isi {
    use crate::*;
    mod asset {
        use crate::*;
        // HANDLERS
    }
    pub fn check(world: WorldTransaction<'_, '_>, actor: u32, key: &AssetId) -> bool {
        match asset::ensure_user_numeric_asset_source_authority(&StateTransaction { world }, &actor, key) {
            Ok(()) => true,
            Err(Error::InvariantViolation(message)) => { assert!(!message.is_empty()); false }
        }
    }
}}
fn main() {
    use Permission::*;
    for private in [false, true] {
        for custody in [None, Some((1, 2)), Some((9, 2)), Some((1, 9))] {
            for actor in [1, 3] {
                for scope in [None, Some(7)] {
                    let key = AssetId(1, 2, scope);
                    let grants = [
                        None, Some(vec![]), Some(vec![Other]),
                        Some(vec![CanTransferAsset { asset: AssetId(1, 2, Some(8)) }]),
                        Some(vec![CanTransferAsset { asset: AssetId(9, 2, scope) }]),
                        Some(vec![CanTransferAssetWithDefinition { asset_definition: 9 }]),
                        Some(vec![Other, CanTransferAsset { asset: key.clone() }]),
                        Some(vec![CanTransferAssetWithDefinition { asset_definition: 2 }]),
                    ];
                    for direct in &grants {
                        for role in 0..=grants.len() {
                            let mut roles = BTreeMap::new();
                            // Role 0 has no record. Case 8 has a valid but unassigned role.
                            if let Some(ps) = &grants[role.min(7)] {
                                roles.insert(1, Role(ps));
                            }
                            let world = WorldTransaction {
                                parameters: Parameters(custody.map(|(a,d)| Policy {
                                    sponsor_vault_custody_account_id: a, fee_asset_id: d,
                                })),
                                private, actor, direct: direct.as_deref(), roles, assigned: role < 8,
                            };
                            println!("{}", smartcontracts::isi::check(world, actor, &key));
                        }
                    }
                }
            }
        }
    }
}
"""

MODEL = """
import Fastpq.Security.TransferPolicy
open Fastpq.Security.TransferPolicy
def main : IO Unit := do
  for fees in [false, true] do
    for custody in [none, some (1,2), some (9,2), some (1,9)] do
      for actor in [1, 3] do
        for scope in [none, some (7 : UInt64)] do
          let key : Asset := ⟨1,2,scope⟩
          let grants : Array (Option (List Permission)) := #[
            none, some [], some [.other 0], some [.asset ⟨1,2,some 8⟩],
            some [.asset ⟨9,2,scope⟩], some [.definition 9],
            some [.other 0,.asset key], some [.definition 2]]
          for direct in grants do
            for role in [:9] do
              let w : World := ⟨fees, custody, fun _ => direct,
                fun _ => if role = 8 then [] else [0,1],
                fun r => if r = 1 then grants[min 7 role]! else none⟩
              IO.println (check w actor key)
"""


def test_transfer_policy(tmp_path, monkeypatch):
    """Compare the extracted Rust functions, Lean and an independent decision table."""
    if not shutil.which("rustc") or not shutil.which("lake"):
        pytest.skip("requires rustc and lake")
    if not (LEAN / ".lake/build/lib/lean/Fastpq/Security/TransferPolicy.olean").is_file():
        pytest.skip("requires lake build Fastpq")
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    catalog = importlib.import_module("isi_catalog")
    path = "crates/iroha_core/src/smartcontracts/isi/asset.rs"
    names = ("ensure_not_private_fee_custody", "ensure_user_numeric_asset_source_authority")
    handlers = "\n".join(catalog.rust_item(f"{path}::fn {name}(")[2] for name in names)
    rust, lean, binary = tmp_path / "source.rs", tmp_path / "Source.lean", tmp_path / "source"
    rust.write_text(RUST.replace("// HANDLERS", handlers), encoding="utf-8")
    lean.write_text(MODEL, encoding="utf-8")
    subprocess.run(["rustc", "--edition=2024", rust, "-o", binary], cwd=ROOT, check=True, timeout=1200)
    actual = subprocess.check_output([binary], text=True).splitlines()
    model = subprocess.check_output(["lake", "env", "lean", "--run", lean], cwd=LEAN, text=True).splitlines()
    cases = product(range(2), range(4), (1, 3), (None, 7), range(8), range(9))
    for case, result, decision in zip(cases, actual, model, strict=True):
        fees, custody, actor, _, direct, role = case
        allowed = not (fees and custody < 2) and (actor == 1 or direct >= 6 or role in (6, 7))
        assert result == decision == str(allowed).lower(), case
    print(f"Matched {len(actual)} Rust and Lean numeric debit decisions.")
