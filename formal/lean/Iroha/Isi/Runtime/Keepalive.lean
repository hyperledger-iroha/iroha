import Iroha.Isi.Runtime.Common

/-! Keepalive: a carrier instruction with no table effect. It succeeds only by consuming the one-shot
binding to its exact standalone signed source, which the executor arms for a direct native frame. -/

namespace Iroha.Isi.Runtime.Keepalive

/-- `SccpForgeryEntrypointBinding`: evidence is absent for a standalone Keepalive. -/
structure Binding where
  evidence : Option Nat
  signed : Nat
  entrypoint : Nat
  index : Nat
  call : Nat
  deriving DecidableEq

structure State where
  /-- `current_direct_sccp_forgery`. -/
  direct : Bool
  /-- `execution_callback_active()`. -/
  callback : Bool
  binding : Option Binding
  txHash : Option Nat
  entrypointHash : Option Nat
  entrypointIndex : Option Nat
  callHash : Option Nat

/-- The binding names the transaction that is executing now. -/
def current (b : Binding) (s : State) : Bool :=
  s.txHash == some b.signed && s.entrypointHash == some b.entrypoint &&
    s.entrypointIndex == some b.index && s.callHash == some b.call

/-- What the executor knows about the instruction it is about to run directly. -/
structure Source where
  direct : Bool
  index : Nat
  authorityMatches : Bool
  signed : Nat
  isKeepalive : Bool
  /-- `valid_shape`: one Keepalive, an Ed25519 authority, empty fee intent. -/
  standalone : Bool

/-- `arm_direct_sccp_forgery` for a Keepalive binding. -/
def arm (x : Source) (s : State) : State :=
  { s with direct := x.direct && x.index == 0 && !s.callback && x.authorityMatches &&
      s.binding.any (fun b => b.signed == x.signed && current b s && b.evidence.isNone &&
        x.isKeepalive && x.standalone) }

def exec (_ : AccountId) : Prog State Unit :=
  update (fun w => [(w.fam.direct && !w.fam.callback &&
      w.fam.binding.any (fun b => b.evidence.isNone && current b w.fam), .unauthorized)])
    (fun w => { w.fam with direct := false, binding := none })

theorem exec_ok (a) (w w' : World State) :
    (exec a).run w = .ok ((), w') ↔
      w.fam.direct = true ∧ w.fam.callback = false ∧
      (∃ b, w.fam.binding = some b ∧ b.evidence = none ∧ current b w.fam = true) ∧
      w' = { w with fam := { w.fam with direct := false, binding := none } } := by
  rw [exec, update_ok]
  simp only [List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true, and_true,
    Bool.and_eq_true, Bool.not_eq_true', Option.any_eq_true, Option.isNone_iff_eq_none, and_assoc]

theorem exec_within (a) : (exec a).Within Effects.tables := update_within _ _

/-- Any account may carry it, but only through the armed binding of its own signed transaction. -/
theorem exec_permissionless (a b : AccountId) (w : World State) : (exec a).run w = (exec b).run w := rfl

/-- One signed source executes at most one Keepalive. -/
theorem exec_once {a} {w w' : World State} (h : (exec a).run w = .ok ((), w')) (b : AccountId) :
    (exec b).run w' = .error .unauthorized := by
  obtain ⟨_, _, _, rfl⟩ := (exec_ok ..).1 h
  simp [exec, update, enforce]

/-- It changes neither value nor permissions. -/
theorem exec_inert {a} {w w' : World State} (h : (exec a).run w = .ok ((), w')) :
    w'.ledger = w.ledger ∧ w'.authz = w.authz ∧ w'.fam.txHash = w.fam.txHash := by
  obtain ⟨_, _, _, rfl⟩ := (exec_ok ..).1 h; exact ⟨rfl, rfl, rfl⟩

inductive Step : World State → World State → Prop
  | exec {w w' a} : (exec a).run w = .ok ((), w') → Step w w'
  | arm {w : World State} {x} : Step w { w with fam := arm x w.fam }
  /-- Entering a callback, or clearing the source before the transaction view is reused. -/
  | leave {w : World State} {c} : Step w { w with fam := { w.fam with callback := c, direct := false } }

/-- An armed frame always rests on a binding of the executing transaction without evidence. -/
def Armed (s : State) : Prop := s.direct = true →
  ∃ b, s.binding = some b ∧ b.evidence = none ∧ current b s = true

theorem step_armed {w w' : World State} (_ : Armed w.fam) (st : Step w w') : Armed w'.fam := by
  cases st with
  | exec h => obtain ⟨_, _, _, rfl⟩ := (exec_ok ..).1 h; intro d; cases d
  | @arm x =>
    intro d
    simp only [arm, Bool.and_eq_true, Option.any_eq_true, Option.isNone_iff_eq_none] at d
    obtain ⟨_, b, hb, ⟨⟨⟨_, h1⟩, h2⟩, _⟩, _⟩ := d
    exact ⟨b, hb, h2, h1⟩
  | leave => intro d; cases d

theorem reach_armed {w w' : World State} (h : Reach Step w w') (p : Armed w.fam) : Armed w'.fam :=
  h.invariant (P := fun w => Armed w.fam) step_armed p

theorem exec_armed {a} {w w' : World State} (p : Armed w.fam) (h : (exec a).run w = .ok ((), w')) :
    Armed w'.fam := step_armed p (.exec h)

isi "iroha.chain.keepalive.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/keepalive.rs::pub fn execute(",
    "crates/iroha_core/src/state/sccp_forgery_entrypoint.rs::pub(crate) fn consume_direct_keepalive(",
    "crates/iroha_core/src/state/sccp_forgery_entrypoint.rs::pub(crate) fn arm_direct_sccp_forgery(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/keepalive.rs::pub fn valid_shape("]
  model := exec
  characterization := [exec_ok]
  effects := [exec_within]
  authority := [exec_permissionless]
  invariant := [exec_once, exec_armed]
  property := [exec_inert]

end Iroha.Isi.Runtime.Keepalive
