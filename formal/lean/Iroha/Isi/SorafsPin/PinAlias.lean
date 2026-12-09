import Iroha.Isi.SorafsPin.PinRetire
import Iroha.Isi.SorafsPin.PinRegister

/-!
# Manifest aliases and the publication assertion

`BindManifestAlias` and the read-only `AssertSorafsPublicationV1`.
-/

namespace Iroha.Isi.SorafsPin.Pin
open Pricing

def boundState (s : State) (a : AccountId) (d : Nat) (p : Pin) (b : Binding) (bound expiry : Nat) :
    State :=
  let cleared := match p.alias with
    | some x => if x.name ≠ b.name then dropAlias s.aliases x.name d else s.aliases
    | none => s.aliases
  { s with
    aliases := bindAlias cleared b d a bound expiry
    pins := s.pins.put d { p with alias := some b } }

/-- The approval epoch of an approved pin. -/
def Status.approvedAt : Status → Option Nat
  | .approved e => some e
  | _ => none

/-- `BindManifestAlias`. -/
def BindAlias.exec (a : AccountId) (d : Nat) (b : Binding) (bound expiry : Nat) :
    Prog State Unit := do
  requirePerm a aliasPerm
  require (decide (bound ≤ expiry)) .malformed
  let w ← view
  let p ← expect (w.fam.pins.get d) .notFound
  require (b.ok p.cid bound expiry) .verification
  let e ← expect p.status.approvedAt .policy
  require (decide (e ≤ bound)) .policy
  require (decide (expiry ≤ p.retention)) .policy
  require (aliasUnique w.fam b.name (some d)) .alreadyExists
  setFam (boundState w.fam a d p b bound expiry)

structure BindAlias.Guards (s : State) (d : Nat) (b : Binding) (bound expiry : Nat) (p : Pin)
    (e : Nat) : Prop where
  ordered : bound ≤ expiry
  stored : s.pins.get d = some p
  proof : b.ok p.cid bound expiry = true
  approved : p.status = .approved e
  after : e ≤ bound
  before : expiry ≤ p.retention
  unique : aliasUnique s b.name (some d) = true

theorem approvedAt_some {st : Status} {e : Nat} : st.approvedAt = some e ↔ st = .approved e := by
  cases st <;> simp [Status.approvedAt]

theorem BindAlias.exec_ok_iff (a : AccountId) (d : Nat) (b : Binding) (bound expiry : Nat)
    (w w' : World State) :
    (BindAlias.exec a d b bound expiry).run w = .ok ((), w') ↔
      w.authz.holds a aliasPerm = true ∧
      ∃ p e, BindAlias.Guards w.fam d b bound expiry p e ∧
        w' = { w with fam := boundState w.fam a d p b bound expiry } := by
  isi_ok [BindAlias.exec, approvedAt_some]
  constructor
  · rintro ⟨h0, h1, p, h2, h3, e, h4, h5, h6, h7, h⟩
    exact ⟨h0, p, ⟨e, h1, h2, h3, h4, h5, h6, h7⟩, h⟩
  · rintro ⟨h0, p, ⟨e, h1, h2, h3, h4, h5, h6, h7⟩, h⟩
    exact ⟨h0, h1, p, h2, h3, e, h4, h5, h6, h7, h⟩

theorem BindAlias.exec_within (a : AccountId) (d : Nat) (b : Binding) (bound expiry : Nat) :
    (BindAlias.exec a d b bound expiry).Within Effects.tables := by
  unfold BindAlias.exec; effects

theorem BindAlias.authority {a d b bound expiry} {w w' : World State}
    (h : (BindAlias.exec a d b bound expiry).run w = .ok ((), w')) :
    w.authz.holds a aliasPerm = true := ((BindAlias.exec_ok_iff ..).1 h).1

/-- A binding never outlives the retention its manifest was paid for, and never predates approval. -/
theorem BindAlias.window {a d b bound expiry} {w w' : World State}
    (h : (BindAlias.exec a d b bound expiry).run w = .ok ((), w')) :
    ∃ p e, w.fam.pins.get d = some p ∧ p.status = .approved e ∧ e ≤ bound ∧ bound ≤ expiry ∧
      expiry ≤ p.retention ∧
      w'.fam.aliases.get b.name = some ⟨b, d, a, bound, expiry⟩ := by
  obtain ⟨_, p, e, g, rfl⟩ := (BindAlias.exec_ok_iff ..).1 h
  exact ⟨p, e, g.stored, g.approved, g.after, g.ordered, g.before, by simp [boundState, bindAlias]⟩

/-- A name owned by another manifest cannot be taken. -/
theorem BindAlias.exclusive {a d b bound expiry} {w w' : World State} {r : AliasRecord}
    (h : (BindAlias.exec a d b bound expiry).run w = .ok ((), w'))
    (hr : w.fam.aliases.get b.name = some r) : r.manifest = d := by
  obtain ⟨_, p, e, g, _⟩ := (BindAlias.exec_ok_iff ..).1 h
  have := g.unique
  simp only [aliasUnique, hr, Bool.and_eq_true] at this
  simpa using this.2

/-- The bound epochs are caller-supplied: they are not compared with consensus time, so a binding may
already be expired, or start in the future, when it is recorded. -/
theorem BindAlias.time_free_counterexample {a d b bound expiry} {w w' : World State}
    (h : (BindAlias.exec a d b bound expiry).run w = .ok ((), w')) (t : Nat) :
    ∃ v, (BindAlias.exec a d b bound expiry).run { w with fam := { w.fam with nowMs := t } } =
      .ok ((), v) := by
  obtain ⟨h0, p, e, g, _⟩ := (BindAlias.exec_ok_iff ..).1 h
  exact ⟨_, (BindAlias.exec_ok_iff ..).2 ⟨h0, p, e, ⟨g.1, g.2, g.3, g.4, g.5, g.6, g.7⟩, rfl⟩⟩

/-! ## Publication assertion -/

structure Assertion where
  challenge : Nat
  minimumHeight : Nat
  minimumHash : Nat
  manifest : Nat
  orderId : OrderId
  revision : Nat
  orderDigest : Nat
  requireComplete : Bool

def Assertion.headerOk (x : Assertion) (s : State) : Bool :=
  decide (x.minimumHeight ≠ 0) && decide (x.challenge ≠ 0) && decide (x.minimumHash ≠ 0) &&
  decide (x.revision ≠ 0) && decide (x.orderDigest ≠ 0) &&
  s.blockHashes (x.minimumHeight - 1) == some x.minimumHash &&
  decide (autoId x.manifest = x.orderId)

def Assertion.pinOk (s : State) (a : AccountId) (p : Pin) : Bool :=
  p.submitter == a && decide (p.status.label = .approved) && decide (s.epoch < p.retention) &&
  p.fee.isSome

def Assertion.orderOk (x : Assertion) (s : State) (p : Pin) (o : Order) : Bool :=
  o.revision == x.revision && o.digest == x.orderDigest && o.manifest == x.manifest &&
  o.target == p.replicas && decide (o.assignments.length = p.replicas) &&
  (match x.requireComplete, o.status with
    | true, .completed _ => o.completions == o.assignments.length
    | false, .pending => decide (s.epoch ≤ o.deadline)
    | false, .completed _ => true
    | _, _ => false)

/-- `AssertSorafsPublicationV1`: reads only. -/
def Publication.exec (a : AccountId) (x : Assertion) : Prog State Unit := do
  let w ← view
  require (x.headerOk w.fam) .policy
  let p ← expect (w.fam.pins.get x.manifest) .policy
  require (Assertion.pinOk w.fam a p) .policy
  let o ← expect (w.fam.orders.get x.orderId) .policy
  require (autoSound x.manifest p x.orderId o) .policy
  require (x.orderOk w.fam p o) .policy

theorem Publication.exec_ok_iff (a : AccountId) (x : Assertion) (w w' : World State) :
    (Publication.exec a x).run w = .ok ((), w') ↔
      x.headerOk w.fam = true ∧ ∃ p, w.fam.pins.get x.manifest = some p ∧
        Assertion.pinOk w.fam a p = true ∧ ∃ o, w.fam.orders.get x.orderId = some o ∧
        autoSound x.manifest p x.orderId o = true ∧ x.orderOk w.fam p o = true ∧ w' = w := by
  isi_ok [Publication.exec]

theorem Publication.exec_within (a : AccountId) (x : Assertion) :
    (Publication.exec a x).Within Effects.none := by
  unfold Publication.exec; effects

/-- The assertion succeeds only for the submitter of a paid, approved, unexpired manifest. -/
theorem Publication.authority {a x} {w w' : World State}
    (h : (Publication.exec a x).run w = .ok ((), w')) :
    ∃ p, w.fam.pins.get x.manifest = some p ∧ p.submitter = a ∧ p.status.label = .approved ∧
      w.fam.epoch < p.retention ∧ p.fee.isSome := by
  obtain ⟨_, p, hp, hk, _⟩ := (Publication.exec_ok_iff ..).1 h
  simp only [Assertion.pinOk, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at hk
  exact ⟨p, hp, hk.1.1.1, hk.1.1.2, hk.1.2, hk.2⟩

/-- It changes no state: the whole world is untouched. -/
theorem Publication.readonly {a x} {w w' : World State}
    (h : (Publication.exec a x).run w = .ok ((), w')) : w' = w := by
  obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := (Publication.exec_ok_iff ..).1 h
  rfl

/-- A complete assertion means every promised replica is assigned and completed. -/
theorem Publication.complete {a x} {w w' : World State} (hx : x.requireComplete = true)
    (h : (Publication.exec a x).run w = .ok ((), w')) :
    ∃ p o e, w.fam.pins.get x.manifest = some p ∧ w.fam.orders.get x.orderId = some o ∧
      o.status = .completed e ∧ o.completions = p.replicas := by
  obtain ⟨_, p, hp, _, o, ho, hs, hk, _⟩ := (Publication.exec_ok_iff ..).1 h
  have hr := (autoSound_replicas hs).1
  simp only [Assertion.orderOk, Bool.and_eq_true] at hk
  have h2 := hk.2
  rw [hx] at h2
  cases hst : o.status with
  | completed e => simp only [hst, beq_iff_eq] at h2; exact ⟨p, o, e, hp, ho, hst, by omega⟩
  | pending => simp [hst] at h2
  | expired e => simp [hst] at h2
  | cancelled e => simp [hst] at h2

end Iroha.Isi.SorafsPin.Pin
