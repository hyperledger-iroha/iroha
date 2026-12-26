/-! Generated from the restored World validation in Core. The common cut type projects
the current read view and the replacement overlay to the same World observations. -/
-- Rust: crates/iroha_core/src/state/deserialize_world.rs::pub(crate) fn validate_parliament_anonymous_tables(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(super) fn validate_runtime_enactment_blocks(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub fn validate_ordered(
-- Rust: crates/iroha_core/src/state/deserialize_world.rs::fn build_state(
-- Rust: crates/iroha_core/src/state.rs::pub fn try_block_and_revert(

namespace ParliamentUpgrade.SnapshotCuts

inductive CutFault (D L : Type) where
  | invalid (reason : String)
  | authority (original : D)
  | local (error : L)
  deriving Repr, DecidableEq

inductive Failure (D E : Type) where
  | statePublication (reason : String)
  | executionDeferred (original : D)
  | worldStorage (original : E)
  deriving Repr, DecidableEq

/-- Core logs the local error and returns the generic verifier deferral. -/
def refused (unavailable : D) (cut : String) : CutFault D L → Failure D E
  | .invalid reason => .statePublication ("restored " ++ cut ++ " anonymous Parliament tables: " ++ reason)
  | .authority original => .executionDeferred original
  | .local _ => .executionDeferred unavailable

/-- `rollback` denotes the admitted replacement overlay of `world` under its original
budget. Each `check` denotes receipt admission on this cut under the same original
budget followed on success by its attempt and board checks. Both see the chain and
network that came with this snapshot. Nat subtraction
on projected u64 heights gives Rust's saturation at genesis. -/
def validate (view : W → C) (rollback : W → B → Except E C)
    (check : C → Chain → Network → Nat → Except (CutFault D L) Unit)
    (unavailable : D) (world : W) (chain : Chain) (network : Network) (height : Nat) (budget : B) :
    Except (Failure D E) Unit :=
  match check (view world) chain network height with
  | .error err => .error (refused unavailable "current" err)
  | .ok () => match rollback world budget with
    | .error err => .error (.worldStorage err)
    | .ok prior => match check prior chain network (height - 1) with
      | .error err => .error (refused unavailable "predecessor" err)
      | .ok () => .ok ()

end ParliamentUpgrade.SnapshotCuts
