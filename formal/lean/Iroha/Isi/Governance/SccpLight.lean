import Iroha.Isi.Governance.Common

/-! SCCP light clients: permissionless advances and equivocation reports (`light_clients.rs`).
Frame decoding, work estimation and header verification are the opaque `Verifier`; installation,
freezing, the compare-and-set hash, the verifier work budget and every table write are explicit. The
weak-subjectivity bound of the signing set is part of the verification. -/

namespace Iroha.Isi.Governance.Sccp.Light

structure Client where
  head : Nat
  set : Nat
  params : Nat
  stride : Nat
  frozen : Option Nat
  hash : Nat
  deriving DecidableEq

structure CSet where
  content : Nat
  superseded : Option Nat
  deriving DecidableEq

/-- What an accepted advance writes (`SccpLcDeltaV1`). -/
structure Delta where
  sets : List (Nat × Nat)
  superseded : List (Nat × Nat)
  checkpoints : List (Nat × Nat)
  head : Option (Nat × Nat)
  deriving DecidableEq

structure State where
  now : Nat
  clients : Nat → Option Client
  sets : Nat × Nat → Option CSet
  checkpoints : Nat × Nat → Option Nat
  /-- Origin bit of a retained permanent Parliament checkpoint. -/
  pinned : Nat × Nat → Bool
  /-- Lowest checkpoint height of a stride bucket. -/
  strides : Nat × Nat → Option Nat
  /-- Reserved verifier work of the transaction, and its remaining `[zk.sccp]` budget. -/
  work : Nat
  workLimit : Nat
  /-- `executing_profiles`: this release implements every active profile. -/
  profiles : Bool

structure Verifier where
  /-- Decoded frame work, `none` for an undecodable or oversized frame. -/
  advanceWork : (frame : Nat) → Option Nat
  pairWork : (a b : Nat) → Option Nat
  advance : State → (network frame : Nat) → Option Delta
  equivocation : State → (network a b : Nat) → Option Nat
  hash : (params head set : Nat) → Option Nat → Nat

/-- `usable_light_client` and the work reservation. -/
def baseChecks (s : State) (n : Nat) (w : Option Nat) : List (Bool × Err) :=
  [(w.isSome, .malformed), (w.all (fun x => decide (s.work + x ≤ s.workLimit)), .policy), (s.profiles, .policy),
   ((s.clients n).all (fun c => c.frozen.isNone), .policy)]

def putSets (n : Nat) (f : Nat × Nat → Option CSet) : List (Nat × Nat) → Nat × Nat → Option CSet
  | [] => f
  | x :: xs => putSets n (put f (n, x.1) (some ⟨x.2, none⟩)) xs

def supersede (n : Nat) (f : Nat × Nat → Option CSet) : List (Nat × Nat) → Nat × Nat → Option CSet
  | [] => f
  | x :: xs => supersede n (put f (n, x.1) ((f (n, x.1)).map (fun s => { s with superseded := some x.2 }))) xs

def lowest (stride : Nat) (n : Nat) (f : Nat × Nat → Option Nat) : List (Nat × Nat) → Nat × Nat → Option Nat
  | [] => f
  | x :: xs => lowest stride n (if stride = 0 then f else
      if (f (n, x.1 / stride)).all (fun l => decide (x.1 < l)) then put f (n, x.1 / stride) (some x.1) else f) xs

def putAll (n : Nat) (f : Nat × Nat → Option Nat) : List (Nat × Nat) → Nat × Nat → Option Nat
  | [] => f
  | x :: xs => putAll n (put f (n, x.1) (some x.2)) xs

/-- `apply_delta`. -/
def applied (v : Verifier) (n : Nat) (c : Client) (d : Delta) (s : State) : State :=
  { s with
    sets := supersede n (putSets n s.sets d.sets) d.superseded
    checkpoints := putAll n s.checkpoints d.checkpoints
    strides := lowest c.stride n s.strides d.checkpoints
    clients := match d.head with
      | some h => put s.clients n (some { c with head := h.1, set := h.2, hash := v.hash c.params h.1 h.2 c.frozen })
      | none => s.clients }

namespace Advance

def checks (v : Verifier) (n frame : Nat) (expected : Option Nat) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  [((s.clients n).isSome, .notFound),
   ((s.clients n).all (fun c => expected.all (· == c.hash)), .policy)] ++ baseChecks s n (v.advanceWork frame) ++
  [((v.advance s n frame).isSome, .verification),
   ((v.advance s n frame).all (fun d => d.checkpoints.all (fun x =>
     !s.pinned (n, x.1) || s.checkpoints (n, x.1) == some x.2)), .policy)]

def after (v : Verifier) (n frame : Nat) (s : State) : State :=
  match s.clients n, v.advance s n frame with
  | some c, some d => { applied v n c d s with work := s.work + (v.advanceWork frame).getD 0 }
  | _, _ => s

def exec (v : Verifier) (_who : AccountId) (n frame : Nat) (expected : Option Nat) : Prog State Unit :=
  writes (checks v n frame expected) (fun w => after v n frame w.fam)

theorem ok_iff (v : Verifier) (who : AccountId) (n frame : Nat) (expected : Option Nat) (w w' : World State) :
    (exec v who n frame expected).run w = .ok ((), w') ↔
      (∀ g ∈ checks v n frame expected w, g.1 = true) ∧ w' = { w with fam := after v n frame w.fam } :=
  writes_ok ..

theorem within (v : Verifier) (who : AccountId) (n frame : Nat) (expected : Option Nat) :
    (exec v who n frame expected).Within Effects.tables := writes_within _ _

/-- Anyone may advance: only the verified frame matters. -/
theorem advance_permissionless {v a b n frame expected w w'}
    (h : (exec v a n frame expected).run w = .ok ((), w')) : (exec v b n frame expected).run w = .ok ((), w') := h

/-- An advance needs an installed, unfrozen client and a verified frame; it never freezes or
unfreezes, never changes the parameters, and touches no other network's client. -/
theorem sound {v who n frame expected w w'} (h : (exec v who n frame expected).run w = .ok ((), w')) :
    ∃ c d, w.fam.clients n = some c ∧ c.frozen = none ∧ v.advance w.fam n frame = some d ∧
      (∃ c', w'.fam.clients n = some c' ∧ c'.frozen = none ∧ c'.params = c.params ∧
        (d.head = none → c' = c)) ∧ ∀ m, m ≠ n → w'.fam.clients m = w.fam.clients m := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc ((w.fam.clients n).isSome, .notFound) (by simp [checks])
  have h₂ := hc ((w.fam.clients n).all (fun c => c.frozen.isNone), .policy) (by simp [checks, baseChecks])
  have h₄ := hc ((v.advance w.fam n frame).isSome, .verification) (by simp [checks])
  obtain ⟨c, hcc⟩ := Option.isSome_iff_exists.1 h₁
  obtain ⟨d, hd⟩ := Option.isSome_iff_exists.1 h₄
  have hf : c.frozen = none := by simpa [hcc] using h₂
  refine ⟨c, d, hcc, hf, hd, ?_, fun m hm => ?_⟩
  · cases hh : d.head with
    | none => exact ⟨c, by simp [after, hcc, hd, applied, hh], hf, rfl, fun _ => rfl⟩
    | some x =>
      exact ⟨{ c with head := x.1, set := x.2, hash := v.hash c.params x.1 x.2 c.frozen },
        by simp only [after, hcc, hd, applied, hh, put_same], hf, rfl, fun e => by cases e⟩
  · simp only [after, hcc, hd, applied]
    cases d.head with
    | none => rfl
    | some x => simp only [put_ne _ _ hm]

/-- Verifier work stays inside the transaction's budget. -/
theorem bounded {v who n frame expected w w'} (h : (exec v who n frame expected).run w = .ok ((), w')) :
    w'.fam.work ≤ w.fam.workLimit := by
  obtain ⟨c, d, hcc, _, hd, _⟩ := sound h
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc ((v.advanceWork frame).isSome, .malformed) (by simp [checks, baseChecks])
  have h₂ := hc ((v.advanceWork frame).all (fun x => decide (w.fam.work + x ≤ w.fam.workLimit)), .policy)
    (by simp [checks, baseChecks])
  obtain ⟨x, hx⟩ := Option.isSome_iff_exists.1 h₁
  simpa [after, hcc, hd, hx] using h₂

isi "iroha.instruction.v1::sccp::AdvanceSccpLightClientV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::    AdvanceSccpLightClientV1 => |instruction, authority, state| light_clients::execute_advance(&instruction, authority, state),", "crates/iroha_core/src/smartcontracts/isi/sccp/light_clients.rs::pub fn execute_advance(", "crates/iroha_core/src/smartcontracts/isi/sccp/light_clients.rs::fn apply_delta(", "crates/iroha_core/src/smartcontracts/isi/sccp/light_clients.rs::pub fn record_checkpoint(", "crates/iroha_sccp/src/light_client/mod.rs::fn usable_light_client<V: SccpLcStateView + ?Sized>(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/light_clients.rs::fn index_checkpoint("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [advance_permissionless]
  invariant := [sound, bounded]

end Advance

namespace ReportEquivocation

def checks (v : Verifier) (n a b : Nat) (w : World State) : List (Bool × Err) :=
  ((w.fam.clients n).isSome, .notFound) :: baseChecks w.fam n (v.pairWork a b) ++
  [((v.equivocation w.fam n a b).isSome, .verification)]

def after (v : Verifier) (n a b : Nat) (s : State) : State :=
  match s.clients n, v.equivocation s n a b with
  | some c, some r =>
    let c' : Client := { c with frozen := some r, hash := v.hash c.params c.head c.set (some r) }
    { s with clients := put s.clients n (some c'), work := s.work + (v.pairWork a b).getD 0 }
  | _, _ => s

def exec (v : Verifier) (_who : AccountId) (n a b : Nat) : Prog State Unit :=
  writes (checks v n a b) (fun w => after v n a b w.fam)

theorem ok_iff (v : Verifier) (who : AccountId) (n a b : Nat) (w w' : World State) :
    (exec v who n a b).run w = .ok ((), w') ↔
      (∀ g ∈ checks v n a b w, g.1 = true) ∧ w' = { w with fam := after v n a b w.fam } := writes_ok ..

theorem within (v : Verifier) (who : AccountId) (n a b : Nat) :
    (exec v who n a b).Within Effects.tables := writes_within _ _

/-- Anyone may report; only a verified conflicting pair freezes the client. -/
theorem report_permissionless {v x y n a b w w'} (h : (exec v x n a b).run w = .ok ((), w')) :
    (exec v y n a b).run w = .ok ((), w') := h

/-- A verified equivocation freezes an unfrozen client and leaves its head where it was. -/
theorem freezes {v who n a b w w'} (h : (exec v who n a b).run w = .ok ((), w')) : ∃ c r c',
    w.fam.clients n = some c ∧ c.frozen = none ∧ v.equivocation w.fam n a b = some r ∧
    w'.fam.clients n = some c' ∧ c'.frozen = some r ∧ c'.head = c.head ∧ c'.set = c.set := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc ((w.fam.clients n).isSome, .notFound) (by simp [checks])
  have h₂ := hc ((w.fam.clients n).all (fun c => c.frozen.isNone), .policy) (by simp [checks, baseChecks])
  have h₃ := hc ((v.equivocation w.fam n a b).isSome, .verification) (by simp [checks])
  obtain ⟨c, hcc⟩ := Option.isSome_iff_exists.1 h₁
  obtain ⟨r, hr⟩ := Option.isSome_iff_exists.1 h₃
  exact ⟨c, r, { c with frozen := some r, hash := v.hash c.params c.head c.set (some r) }, hcc,
    by simpa [hcc] using h₂, hr, by simp only [after, hcc, hr, put_same], rfl, rfl, rfl⟩

isi "iroha.instruction.v1::sccp::ReportSccpLightClientEquivocationV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::    ReportSccpLightClientEquivocationV1 => |instruction, authority, state| light_clients::execute_report_equivocation(&instruction, authority, state),", "crates/iroha_core/src/smartcontracts/isi/sccp/light_clients.rs::pub fn execute_report_equivocation("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [report_permissionless]
  invariant := [freezes]

end ReportEquivocation
end Iroha.Isi.Governance.Sccp.Light
