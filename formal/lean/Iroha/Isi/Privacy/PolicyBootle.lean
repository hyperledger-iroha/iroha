import Iroha.Isi.Privacy.Governance

/-! The Bootle/Lantern issuer-policy range of `privacy_commitments`. Keys iterate once in
storage order. Registration validates the entire range. A successor reads only its keyed row.
The matrix shape and sparse-key test are arithmetic. Only digests, canonical encoding and
fixed cryptographic profile construction are parameters. -/
namespace Iroha.Isi.Privacy.Bootle

abbrev Key := Nat × Nat
abbrev Matrix := List (List Nat)

structure Contents where
  parameterId : Nat
  parameterDigest : Nat
  matrix : Matrix
  disclosure : UInt8
  values : List (List Nat)
  deriving DecidableEq, Inhabited

structure Policy where
  key : Key
  epoch : Nat
  active : Bool
  contents : Contents
  digest : Nat
  deriving DecidableEq, Inhabited

inductive Operation | register | rotate | revoke deriving DecidableEq

structure Crypto where
  material : Protocol → Bool
  frame : Operation → Policy → Option Nat → Option Nat
  parameterHash : Nat → Matrix → Option Nat
  recordHash : Policy → Option Nat

def matrixValid (m : Matrix) : Bool :=
  let get := fun (row col : Nat) => m[row*8+col]?.getD []
  let first := (List.range 8).flatMap fun r => get r 0
  m.length == 64 && m.all (fun p => p.length == 64 && p.all (fun v => decide (v < 12289))) &&
  m.any (fun p => p.any (· != 0)) &&
  (List.range 8).all (fun r => (List.range 8).all fun c =>
    let p := get ((r+8-c)%8) 0
    get r c == (if c ≤ r then p else
      ((12289-p[63]?.getD 0)%12289) :: p.take 63)) &&
  decide (256 ≤ (first.filter (· != 0)).length)

def valid (c : Crypto) (p : Policy) : Bool :=
  let v := p.contents
  p.key.1 != 0 && p.key.2 != 0 && p.epoch != 0 && decide (p.epoch ≤ u64Max) &&
    v.parameterId != 0 && v.parameterDigest != 0 && matrixValid v.matrix &&
    c.parameterHash v.parameterId v.matrix == some v.parameterDigest &&
    v.values.length == 8 && v.values.zipIdx.all (fun (xs, i) =>
      decide (xs.length ≤ 32) && (v.disclosure.toNat.testBit i || xs.isEmpty) &&
      decide (xs.Pairwise (· < ·))) &&
    p.digest != 0 && c.recordHash {p with digest := 0} == some p.digest

structure Row where
  key : Key
  /-- None denotes a non-issuer-policy provenance under this typed key. -/
  policy : Option Policy
  height : Nat

def Row.valid (r : Row) (c : Crypto) : Bool :=
  r.key.1 != 0 && r.key.2 != 0 && r.height != 0 &&
  r.policy.any fun p => Bootle.valid c p && p.key == r.key

structure State where
  ctx : BlockCtx
  budget : Budget
  protocols : Protocol → Option ProtocolPolicy
  rows : List Row

def successorChecks (c : Crypto) (op : Operation) (p : Policy) (expected : Option Nat)
    (s : State) : List (Bool × Err) :=
  let row := s.rows.find? (fun r => r.key == p.key)
  let old := (row.bind Row.policy).getD default
  [(expected.any (· != 0), .malformed), (p.key.1 != 0 && p.key.2 != 0, .malformed),
   (row.isSome, .notFound), (row.any (fun r => r.valid c), .policy),
   (expected == some old.digest, .policy), (valid c old, .policy), (valid c p, .malformed),
   (old.active, .policy), (p.key == old.key, .policy), (decide (old.epoch < u64Max), .arithmetic),
   (p.epoch == old.epoch + 1, .policy), (p.contents != old.contents || p.active != old.active, .policy),
   (p.active == (op == .rotate), .policy), (op != .revoke || p.contents == old.contents, .policy)]

def checks (c : Crypto) (op : Operation) (p : Policy) (expected : Option Nat) (w : World State) :
    List (Bool × Err) :=
  let s := w.fam
  let n := c.frame op p expected
  [(n.isSome && decide (n.getD 0 ≤ u64Max), .malformed), (s.budget.admits (n.getD 0), .policy),
   (admitted c.material s.protocols .bootle s.ctx.height, .policy)] ++
  (match op with
    | .register =>
      [(valid c p && p.epoch == 1 && p.active, .malformed),
       (decide (s.rows.length ≤ 4096) && s.rows.all (fun r => r.valid c), .policy),
       (decide (s.rows.length < 4096), .policy), (p.key.1 != 0 && p.key.2 != 0, .malformed),
       (!s.rows.any (fun r => r.key == p.key), .alreadyExists)]
    | .rotate | .revoke => successorChecks c op p expected s) ++
  [(valid c p && s.ctx.height != 0, .malformed), (s.budget.admits (n.getD 0), .policy)]

def after (c : Crypto) (op : Operation) (p : Policy) (expected : Option Nat) (w : World State) : State :=
  let s := w.fam
  {s with budget := s.budget.charge ((c.frame op p expected).getD 0)
          rows := ⟨p.key, some p, s.ctx.height⟩ :: s.rows.filter (fun r => r.key != p.key)}

def exec (op : Operation) (c : Crypto) (a : AccountId) (p : Policy) (expected : Option Nat) :
    Prog State Unit := governedWrite State.ctx a (checks c op p expected) (after c op p expected)

theorem ok_iff (op : Operation) (c : Crypto) (a : AccountId) (p : Policy) (d : Option Nat)
    (w w' : World State) :
    (exec op c a p d).run w = .ok ((), w') ↔ Governed State.ctx a w ∧
      (∀ g ∈ checks c op p d w, g.1 = true) ∧ w' = {w with fam := after c op p d w} :=
  governedWrite_ok ..

theorem within (op : Operation) (c : Crypto) (a : AccountId) (p : Policy) (d : Option Nat) :
    (exec op c a p d).Within Effects.tables := governedWrite_within _ _ _ _

theorem authority (h : (exec op c a p d).run w = .ok ((), w')) : Governed State.ctx a w :=
  ((ok_iff ..).1 h).1

/-- Every registered key has one row, including after arbitrary mixtures of the three operations. -/
def Unique (s : State) := (s.rows.map Row.key).Nodup

theorem unique_after (h : (exec op c a p d).run w = .ok ((), w')) (hu : Unique w.fam) :
    Unique w'.fam := by
  obtain ⟨_, _, rfl⟩ := (ok_iff ..).1 h
  unfold Unique at *
  simp only [after, List.map_cons, List.nodup_cons]
  constructor
  · simp
  · exact ((List.filter_sublist (p := fun r : Row => r.key != p.key)).map Row.key).nodup hu

inductive Reachable (c : Crypto) (origin : World State) : World State → Prop
  | initial : Reachable c origin origin
  | next : Reachable c origin w → (exec op c a p d).run w = .ok ((), w') → Reachable c origin w'

theorem reachable_unique (h : Reachable c origin w) (hu : Unique origin.fam) : Unique w.fam := by
  induction h with
  | initial => exact hu
  | next _ hs ih => exact unique_after hs ih

/-- Rotating or revoking binds the digest in the signed expectation to the old record and advances
exactly one epoch. -/
theorem next_revision (hn : op ≠ .register) (h : (exec op c a p d).run w = .ok ((), w')) :
    ∃ row old, w.fam.rows.find? (fun r => r.key == p.key) = some row ∧ row.policy = some old ∧
      old.active = true ∧ d = some old.digest ∧ p.epoch = old.epoch + 1 := by
  have hg := ((ok_iff ..).1 h).2.1
  let row := w.fam.rows.find? (fun r => r.key == p.key)
  let old := (row.bind Row.policy).getD default
  have mem : ∀ g ∈ successorChecks c op p d w.fam, g ∈ checks c op p d w := by
    cases op <;> simp_all [checks]
  have hr : row.any (fun r => r.valid c) = true := hg (row.any (fun r => r.valid c), .policy) (mem _ (by simp [successorChecks, row]))
  have ha : old.active = true := hg (old.active, .policy) (mem _ (by simp [successorChecks, old, row]))
  have hd : d = some old.digest := beq_iff_eq.mp (hg (d == some old.digest, .policy) (mem _ (by simp [successorChecks, old, row])))
  have he : p.epoch = old.epoch+1 := beq_iff_eq.mp (hg (p.epoch == old.epoch+1, .policy) (mem _ (by simp [successorChecks, old, row])))
  cases hr' : row with
  | none => simp [hr'] at hr
  | some r =>
    cases hp : r.policy with
    | none => simp [hr', Row.valid, hp] at hr
    | some prev =>
      have ho : old = prev := by simp [old, hr', hp]
      exact ⟨r, prev, hr', hp, ho ▸ ha, ho ▸ hd, ho ▸ he⟩

def register (c : Crypto) (a : AccountId) (p : Policy) := exec .register c a p none

theorem register_ok (c : Crypto) (a : AccountId) (p : Policy) (w w' : World State) :
    (register c a p).run w = .ok ((), w') ↔ Governed State.ctx a w ∧
      (∀ g ∈ checks c .register p none w, g.1 = true) ∧ w' = {w with fam := after c .register p none w} :=
  ok_iff ..

theorem register_effects (c : Crypto) (a : AccountId) (p : Policy) :
    (register c a p).Within Effects.tables := within _ _ _ _ _

theorem register_authority (h : (register c a p).run w = .ok ((), w')) : Governed State.ctx a w := authority h

theorem register_unique (h : (register c a p).run w = .ok ((), w')) (hu : Unique w.fam) : Unique w'.fam :=
  unique_after h hu

isi "iroha.privacy.register_bootle_lantern_issuer_policy.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for RegisterPrivacyBootleLanternIssuerPolicyV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn require_admitted_bootle_lantern_protocol",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_data_model/src/privacy/statements.rs::impl BootleLanternIssuerPolicyV1",
    "crates/iroha_data_model/src/privacy/statements.rs::pub fn validate_r512_multiplication_structure_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn privacy_bootle_lantern_issuer_policy_count_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn bootle_lantern_issuer_policy_governance(",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := register
  characterization := [register_ok]
  effects := [register_effects]
  authority := [register_authority]
  invariant := [register_unique]

def rotate (c : Crypto) (a : AccountId) (p : Policy) (expected : Nat) := exec .rotate c a p (some expected)

theorem rotate_ok (c : Crypto) (a : AccountId) (p : Policy) (expected : Nat) (w w' : World State) :
    (rotate c a p expected).run w = .ok ((), w') ↔ Governed State.ctx a w ∧
      (∀ g ∈ checks c .rotate p (some expected) w, g.1 = true) ∧ w' = {w with fam := after c .rotate p (some expected) w} :=
  ok_iff ..

theorem rotate_effects (c : Crypto) (a : AccountId) (p : Policy) (expected : Nat) :
    (rotate c a p expected).Within Effects.tables := within _ _ _ _ _

theorem rotate_authority (h : (rotate c a p expected).run w = .ok ((), w')) : Governed State.ctx a w := authority h

theorem rotate_unique (h : (rotate c a p expected).run w = .ok ((), w')) (hu : Unique w.fam) : Unique w'.fam :=
  unique_after h hu

theorem rotate_revision (h : (rotate c a p expected).run w = .ok ((), w')) :
    ∃ row old, w.fam.rows.find? (fun r => r.key == p.key) = some row ∧ row.policy = some old ∧
      old.active = true ∧ some expected = some old.digest ∧ p.epoch = old.epoch + 1 :=
  next_revision (op := .rotate) (by decide) h

isi "iroha.privacy.rotate_bootle_lantern_issuer_policy.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for RotatePrivacyBootleLanternIssuerPolicyV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn require_admitted_bootle_lantern_protocol",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_data_model/src/privacy/statements.rs::impl BootleLanternIssuerPolicyV1",
    "crates/iroha_data_model/src/privacy/statements.rs::pub fn validate_r512_multiplication_structure_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn load_privacy_bootle_lantern_issuer_policy_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn bootle_lantern_issuer_policy_governance(",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := rotate
  characterization := [rotate_ok]
  effects := [rotate_effects]
  authority := [rotate_authority]
  invariant := [rotate_unique, rotate_revision]

def revoke (c : Crypto) (a : AccountId) (p : Policy) (expected : Nat) := exec .revoke c a p (some expected)

theorem revoke_ok (c : Crypto) (a : AccountId) (p : Policy) (expected : Nat) (w w' : World State) :
    (revoke c a p expected).run w = .ok ((), w') ↔ Governed State.ctx a w ∧
      (∀ g ∈ checks c .revoke p (some expected) w, g.1 = true) ∧ w' = {w with fam := after c .revoke p (some expected) w} :=
  ok_iff ..

theorem revoke_effects (c : Crypto) (a : AccountId) (p : Policy) (expected : Nat) :
    (revoke c a p expected).Within Effects.tables := within _ _ _ _ _

theorem revoke_authority (h : (revoke c a p expected).run w = .ok ((), w')) : Governed State.ctx a w := authority h

theorem revoke_unique (h : (revoke c a p expected).run w = .ok ((), w')) (hu : Unique w.fam) : Unique w'.fam :=
  unique_after h hu

theorem revoke_revision (h : (revoke c a p expected).run w = .ok ((), w')) :
    ∃ row old, w.fam.rows.find? (fun r => r.key == p.key) = some row ∧ row.policy = some old ∧
      old.active = true ∧ some expected = some old.digest ∧ p.epoch = old.epoch + 1 :=
  next_revision (op := .revoke) (by decide) h

isi "iroha.privacy.revoke_bootle_lantern_issuer_policy.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for RevokePrivacyBootleLanternIssuerPolicyV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn require_admitted_bootle_lantern_protocol",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_data_model/src/privacy/statements.rs::impl BootleLanternIssuerPolicyV1",
    "crates/iroha_data_model/src/privacy/statements.rs::pub fn validate_r512_multiplication_structure_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn load_privacy_bootle_lantern_issuer_policy_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn bootle_lantern_issuer_policy_governance(",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := revoke
  characterization := [revoke_ok]
  effects := [revoke_effects]
  authority := [revoke_authority]
  invariant := [revoke_unique, revoke_revision]

end Iroha.Isi.Privacy.Bootle
