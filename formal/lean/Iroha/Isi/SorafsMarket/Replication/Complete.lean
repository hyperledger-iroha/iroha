import Iroha.Isi.SorafsMarket.Replication.Types

/-! # SoraFS replication orders: provider completions and expiry -/

namespace Iroha.Isi.SorafsMarket.Replication

structure Complete where
  order : Nat
  provider : Nat
  epoch : Nat
  revision : Nat
  auth : Auth
  anchor : Anchor

def Complete.record (c : Complete) (a : AccountId) : Completion :=
  ⟨c.provider, a, c.epoch, c.revision, c.auth, c.anchor⟩

/-- The anchor names a committed block of this chain. -/
def Anchor.committed (x : Ctx) (a : Anchor) : Bool := a.valid && x.hash a.height == some a.hash

/-- Every condition of a first completion of this provider. -/
def Complete.admitted (x : Ctx) (c : Complete) (a : AccountId) (s : State) (r : Rec) : Bool :=
  s.owners.get c.provider == some c.auth.owner && a == c.auth.signer &&
  s.auths.get c.provider == some c.auth && r.status == .pending &&
  decide (r.issued ≤ c.epoch ∧ c.epoch ≤ r.deadline) &&
  (match s.pins.get r.manifest with
    | none => false
    | some p => p.cid == r.cid && p.active && (!s.isAuto r.id || s.autoOk p r)) &&
  decide (c.epoch ≤ x.now) && decide (x.now ≤ r.deadline) &&
  r.done.getLast?.all (fun p => decide (p.epoch ≤ c.epoch))

def Complete.next (c : Complete) (a : AccountId) (r : Rec) : Rec :=
  { r with
    done := r.done ++ [c.record a]
    status := if (r.done ++ [c.record a]).length == r.order.target then .completed c.epoch
      else r.status }

def Complete.exec (x : Ctx) (a : AccountId) (c : Complete) : Prog State Unit := do
  require (c.provider != 0) .unauthorized
  requirePerm a (completes c.provider)
  require (c.revision != 0 && c.auth.policy.valid && c.anchor.committed x) .malformed
  let w ← view
  let r ← expect (w.fam.orders.get c.order) .notFound
  require (r.valid w.fam.syntaxOk) .malformed
  require (r.revision == c.revision) .policy
  require (r.order.assigns.any (·.provider == c.provider)) .policy
  match r.done.find? (·.provider == c.provider) with
  | some old => require (old == c.record a) .policy
  | none =>
    require (c.admitted x a w.fam r) .policy
    setFam { w.fam with orders := w.fam.orders.put c.order (c.next a r) }

/-- The state after a completion: unchanged for an exact replay. -/
def Complete.after (c : Complete) (a : AccountId) (s : State) (r : Rec) : State :=
  match r.done.find? (·.provider == c.provider) with
  | some _ => s
  | none => { s with orders := s.orders.put c.order (c.next a r) }

def Complete.accepted (x : Ctx) (c : Complete) (a : AccountId) (s : State) (r : Rec) : Prop :=
  match r.done.find? (·.provider == c.provider) with
  | some old => old = c.record a
  | none => c.admitted x a s r = true

theorem Complete.ok_iff (x a c w w') : (Complete.exec x a c).run w = .ok ((), w') ↔
    (c.provider != 0) = true ∧ w.authz.holds a (completes c.provider) = true ∧
    (c.revision != 0) = true ∧ c.auth.policy.valid = true ∧ c.anchor.committed x = true ∧
    ∃ r, w.fam.orders.get c.order = some r ∧ r.valid w.fam.syntaxOk = true ∧
    r.revision = c.revision ∧ r.order.assigns.any (·.provider == c.provider) = true ∧
    c.accepted x a w.fam r ∧ w' = { w with fam := c.after a w.fam r } := by
  isi_ok [Complete.exec]
  refine and_congr_right fun _ => and_congr_right fun _ => and_congr_right fun _ =>
    and_congr_right fun _ => and_congr_right fun _ => exists_congr fun r =>
    and_congr_right fun _ => and_congr_right fun _ => and_congr_right fun _ =>
    and_congr_right fun _ => ?_
  unfold Complete.accepted Complete.after
  cases r.done.find? (·.provider == c.provider) with
  | some old => simp only [require_ok_iff, beq_iff_eq]
  | none => isi_ok [and_self]

theorem Complete.within (x a c) : (Complete.exec x a c).Within Effects.tables := by
  unfold Complete.exec; effects

/-- A new completion is signed by the exact governed completion signer of the provider's owner. -/
theorem Complete.authority {x a c w w'} (h : (Complete.exec x a c).run w = .ok ((), w')) :
    w.authz.holds a (completes c.provider) = true ∧
    ∃ r, w.fam.orders.get c.order = some r ∧
      (r.done.find? (·.provider == c.provider) = none →
        w.fam.auths.get c.provider = some c.auth ∧ a = c.auth.signer ∧
        w.fam.owners.get c.provider = some c.auth.owner) := by
  obtain ⟨_, hp, _, _, _, r, hr, _, _, _, hacc, _⟩ := (Complete.ok_iff ..).1 h
  refine ⟨hp, r, hr, fun hn => ?_⟩
  simp only [Complete.accepted, hn, Complete.admitted, Bool.and_eq_true, beq_iff_eq] at hacc
  exact ⟨hacc.1.1.1.1.1.1.2, hacc.1.1.1.1.1.1.1.2, hacc.1.1.1.1.1.1.1.1⟩

/-- Deadline discipline and the redundancy target: a new completion lies inside the order window,
is not later than consensus time, and never exceeds the target number of replicas. -/
theorem Complete.bounded {x a c w w' r} (h : (Complete.exec x a c).run w = .ok ((), w'))
    (hr : w.fam.orders.get c.order = some r)
    (hn : r.done.find? (·.provider == c.provider) = none) :
    r.issued ≤ c.epoch ∧ c.epoch ≤ r.deadline ∧ x.now ≤ r.deadline ∧ c.epoch ≤ x.now ∧
    (c.next a r).done.length ≤ r.order.target ∧ r.status = .pending := by
  obtain ⟨_, _, _, _, _, r', hr', hv, _, _, hacc, _⟩ := (Complete.ok_iff ..).1 h
  rw [hr] at hr'; cases hr'
  simp only [Complete.accepted, hn, Complete.admitted, Bool.and_eq_true, beq_iff_eq,
    decide_eq_true_eq] at hacc
  obtain ⟨⟨⟨⟨⟨⟨_, hs⟩, hw⟩, _⟩, h1⟩, h2⟩, _⟩ := hacc
  refine ⟨hw.1, hw.2, h2, h1, ?_, hs⟩
  simp only [Rec.valid, Bool.and_eq_true] at hv
  have hl := hv.2
  simp only [Rec.lifecycle, hs, decide_eq_true_eq] at hl
  simp [Complete.next]; omega

/-- A provider completes an order at most once: a later completion must be the identical replay and
changes nothing. -/
theorem Complete.once {x a c w w' r old} (h : (Complete.exec x a c).run w = .ok ((), w'))
    (hr : w.fam.orders.get c.order = some r)
    (ho : r.done.find? (·.provider == c.provider) = some old) :
    old = c.record a ∧ w' = w := by
  obtain ⟨_, _, _, _, _, r', hr', _, _, _, hacc, rfl⟩ := (Complete.ok_iff ..).1 h
  rw [hr] at hr'; cases hr'
  simp only [Complete.accepted, ho] at hacc
  exact ⟨hacc, by simp [Complete.after, ho]⟩

/-! ## Expiry -/

structure Expire where
  order : Nat
  epoch : Nat

/-- The Musubi location bound to the order, if it is active. -/
def Expire.location (e : Expire) (s : State) : Option Nat :=
  (s.byOrder.get e.order).bind (·.location)

/-- Stored-record checks of an expiry. -/
def Expire.sound (_e : Expire) (s : State) (r : Rec) : Bool :=
  r.valid s.syntaxOk &&
  (match s.pins.get r.manifest with
    | none => false
    | some p => p.cid == r.cid && (!s.isAuto r.id || s.autoOk p r))

/-- The state after a first expiry, or a refusal by the Musubi family. -/
def Expire.next (M : Musubi) (e : Expire) (s : State) (r : Rec) : Option State :=
  let s1 := { s with orders := s.orders.put e.order { r with status := .expired e.epoch } }
  match e.location s with
  | none => some s1
  | some k => do
    chk (M.mayInvalidate s k)
    let m ← M.refresh s1 k
    some { s1 with musubi := m }

def Expire.exec (M : Musubi) (x : Ctx) (a : AccountId) (e : Expire) : Prog State Unit := do
  requirePerm a issues
  let w ← view
  let r ← expect (w.fam.orders.get e.order) .notFound
  require (e.sound w.fam r) .malformed
  if r.status = .expired e.epoch then pure () else do
    require (r.status == .pending) .policy
    require (r.deadline < e.epoch) .policy
    require (e.epoch ≤ x.now) .policy
    let s ← expect (e.next M w.fam r) .policy
    setFam s

def Expire.accepted (M : Musubi) (x : Ctx) (e : Expire) (s : State) (r : Rec) (s' : State) : Prop :=
  if r.status = .expired e.epoch then s' = s
  else r.status = .pending ∧ r.deadline < e.epoch ∧ e.epoch ≤ x.now ∧ e.next M s r = some s'

theorem Expire.ok_iff (M x a e w w') : (Expire.exec M x a e).run w = .ok ((), w') ↔
    w.authz.holds a issues = true ∧
    ∃ r, w.fam.orders.get e.order = some r ∧ e.sound w.fam r = true ∧
    ∃ s', e.accepted M x w.fam r s' ∧ w' = { w with fam := s' } := by
  isi_ok [Expire.exec]
  refine and_congr_right fun _ => exists_congr fun r => and_congr_right fun _ =>
    and_congr_right fun _ => ?_
  unfold Expire.accepted
  by_cases h : r.status = .expired e.epoch
  · simp only [h, if_true, pure_ok_iff]
    exact ⟨fun h => ⟨_, rfl, h.2⟩, fun ⟨s, hs, h⟩ => ⟨trivial, by rw [h, hs]⟩⟩
  · simp only [h, if_false]
    isi_ok [and_self]

theorem Expire.within (M x a e) : (Expire.exec M x a e).Within Effects.tables := by
  unfold Expire.exec; effects

theorem Expire.authority {M x a e w w'} (h : (Expire.exec M x a e).run w = .ok ((), w')) :
    w.authz.holds a issues = true := ((Expire.ok_iff ..).1 h).1

/-- A fulfilled, cancelled or differently expired order never becomes expired, and no order expires
before its deadline has passed at consensus time. -/
theorem Expire.discipline {M x a e w w' r} (h : (Expire.exec M x a e).run w = .ok ((), w'))
    (hr : w.fam.orders.get e.order = some r) :
    r.status = .expired e.epoch ∨
      (r.status = .pending ∧ r.deadline < e.epoch ∧ e.epoch ≤ x.now) := by
  obtain ⟨_, r', hr', _, s', hs, _⟩ := (Expire.ok_iff ..).1 h
  rw [hr] at hr'; cases hr'
  unfold Expire.accepted at hs
  split at hs
  · exact Or.inl ‹_›
  · exact Or.inr ⟨hs.1, hs.2.1, hs.2.2.1⟩

isi "iroha.instruction.v1::sorafs::CompleteReplicationOrder" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::CompleteReplicationOrder",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn provider_ingest_anchor_matches_committed_prefix(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::pub(crate) fn validate_stored_automatic_replication_order(",
    "crates/iroha_core/src/query/provider_ingest_source.rs::pub fn has_provider_completion_permission_v1("]
  model := Complete.exec
  characterization := [Complete.ok_iff]
  effects := [Complete.within]
  authority := [Complete.authority]
  invariant := [Complete.bounded, Complete.once]

isi "iroha.instruction.v1::sorafs::ExpireReplicationOrder" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::ExpireReplicationOrder",
    "crates/iroha_core/src/smartcontracts/isi/musubi.rs::pub(crate) fn ensure_locations_may_be_invalidated(",
    "crates/iroha_core/src/smartcontracts/isi/musubi.rs::pub(crate) fn refresh_musubi_locations("]
  model := Expire.exec
  characterization := [Expire.ok_iff]
  effects := [Expire.within]
  authority := [Expire.authority]
  invariant := [Expire.discipline]

end Iroha.Isi.SorafsMarket.Replication
