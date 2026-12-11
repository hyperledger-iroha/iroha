import Iroha.Isi.PrivateSwap.Tables

/-!
# Swap pools: registration and the liquidity provider's book update

A pool is registered at its initial head for the signer, who becomes its owner; its identifier is
derived from the network, the owner and a nonce. Only the owner may replace the head, by a
compare-and-set on the exact current head that takes the same exclusion key as a priced
registration: no update while a registered bundle holds the pool, and at most one successor per
head (the transition table is keyed by pool and old epoch).
-/

namespace Iroha.Isi.PrivateSwap

open Iroha.Isi.Privacy (putRow)
open Iroha.Isi.Privacy.Settlement (admittedNow)

/-! ## `iroha.private_swap.register_pool.v1` -/

/-- The registered record: owned by the signer, at its initial head. -/
def poolRecord (r : Rules) (a : AccountId) (x : RegisterPool) : PoolRecord :=
  ⟨a, x.nonce, x.config, r.configDigest x.config, x.head, x.head⟩

/-- `apply_private_swap_pool_registration_v1` after the carrier: admission for a new obligation,
the derived identifier, an admitted ladder, a free identifier, and both sides governed. -/
def poolChecks (r : Rules) (s : State) (a : AccountId) (x : RegisterPool) (pid : Nat) : Bool :=
  admittedNow r.crypto s.notes && r.registerValid x && x.config.pool == pid && r.ladder x.config &&
  (s.pools pid).isNone && (s.headLocks pid).isNone && (s.transitions (pid, 0)).isNone &&
  s.notes.ctx.height != 0 && governed s x.config.base && governed s x.config.quote &&
  r.recordValid s.network (poolRecord r a x)

structure PoolPlan where
  carrier : Carrier
  pool : Nat

def poolPlan (r : Rules) (s : State) (a : AccountId) (x : RegisterPool) : Option PoolPlan := do
  let k ← consume r s .registerPool (r.poolIdentity x)
  let _ ← position s
  let pid ← r.poolId s.network a x.nonce
  if poolChecks r s a x pid then some ⟨k, pid⟩ else none

def poolAfter (r : Rules) (s : State) (a : AccountId) (x : RegisterPool) (p : PoolPlan) : State :=
  {s with
    carrier := some p.carrier
    pools := putRow s.pools p.pool (some (poolRecord r a x))
    events := s.events ++ [.poolRegistered p.pool (r.configDigest x.config) x.head]}

def registerPool (r : Rules) (a : AccountId) (x : RegisterPool) : Prog State Unit := do
  let s := (← view).fam
  let p ← expect (poolPlan r s a x) .policy
  setFam (poolAfter r s a x p)

theorem registerPool_ok (r : Rules) (a : AccountId) (x : RegisterPool) (w w' : World State) :
    (registerPool r a x).run w = .ok ((), w') ↔
      ∃ p, poolPlan r w.fam a x = some p ∧ w' = {w with fam := poolAfter r w.fam a x p} := by
  isi_ok [registerPool]

theorem registerPool_effects (r : Rules) (a : AccountId) (x : RegisterPool) :
    (registerPool r a x).Within Effects.tables := by
  unfold registerPool; effects

theorem poolPlan_checks {r s a x p} (h : poolPlan r s a x = some p) : poolChecks r s a x p.pool = true := by
  unfold poolPlan at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨_, _, _, _, pid, _, h⟩ := h
  by_cases c : poolChecks r s a x pid = true
  · simp only [c, if_true, Option.some.injEq] at h
    exact h ▸ c
  · simp [c] at h

/-- Anyone may register a pool, and only for itself: the new record is the signer's and it took a
free identifier. -/
theorem registerPool_owner {r a x w w'} (h : (registerPool r a x).run w = .ok ((), w')) :
    ∃ pid, w.fam.pools pid = none ∧ w'.fam.pools pid = some (poolRecord r a x) ∧
      (poolRecord r a x).owner = a := by
  obtain ⟨p, hp, rfl⟩ := (registerPool_ok ..).1 h
  have c := poolPlan_checks hp
  simp only [poolChecks, Bool.and_eq_true, Option.isNone_iff_eq_none, and_assoc] at c
  obtain ⟨_, _, _, _, free, _⟩ := c
  exact ⟨p.pool, free, by simp [poolAfter, putRow], rfl⟩

/-- A registration starts at its initial head and touches no note table. -/
theorem registerPool_frame {r a x w w'} (h : (registerPool r a x).run w = .ok ((), w')) :
    w'.fam.notes = w.fam.notes ∧ w'.fam.staged = w.fam.staged ∧ w'.fam.bundles = w.fam.bundles ∧
      (poolRecord r a x).head = (poolRecord r a x).initial := by
  obtain ⟨p, _, rfl⟩ := (registerPool_ok ..).1 h
  exact ⟨rfl, rfl, rfl, rfl⟩

/-! ## `iroha.private_swap.update_pool.v1` -/

/-- `plan_private_swap_pool_update_v1` after the carrier, the position and the transaction hash: a
structurally valid committed policy, the owner, the configuration, the exact expected head, no
registered bundle holding the pool, an admitted successor and a free successor slot. -/
def updateChecks (r : Rules) (s : State) (a : AccountId) (x : UpdatePool) (record : PoolRecord)
    (successor : Head) : Bool :=
  r.continuation s.notes && r.updateValid x && record.owner == a &&
  record.configDigest == x.configDigest && record.head == x.expected && (s.headLocks x.pool).isNone &&
  r.successorValid record.config successor && (s.transitions (x.pool, record.head.epoch)).isNone

structure UpdatePlan where
  carrier : Carrier
  position : Position
  transaction : Nat
  record : PoolRecord
  successor : Head

def updatePlan (r : Rules) (s : State) (a : AccountId) (x : UpdatePool) : Option UpdatePlan := do
  let k ← consume r s .updatePool (r.updateIdentity x)
  let pos ← position s
  let tx ← s.transaction
  let record ← s.pools x.pool
  let successor ← x.successor
  if updateChecks r s a x record successor then some ⟨k, pos, tx, record, successor⟩ else none

def updateAfter (s : State) (x : UpdatePool) (p : UpdatePlan) : State :=
  {s with
    carrier := some p.carrier
    pools := putRow s.pools x.pool (some {p.record with head := p.successor})
    transitions := putRow s.transitions (x.pool, p.record.head.epoch)
      (some ⟨p.record.head, p.successor, p.position, .lpUpdate p.transaction⟩)
    events := s.events ++ [.poolUpdated x.pool p.record.head p.successor]}

def updatePool (r : Rules) (a : AccountId) (x : UpdatePool) : Prog State Unit := do
  let s := (← view).fam
  let p ← expect (updatePlan r s a x) .policy
  setFam (updateAfter s x p)

theorem updatePool_ok (r : Rules) (a : AccountId) (x : UpdatePool) (w w' : World State) :
    (updatePool r a x).run w = .ok ((), w') ↔
      ∃ p, updatePlan r w.fam a x = some p ∧ w' = {w with fam := updateAfter w.fam x p} := by
  isi_ok [updatePool]

theorem updatePool_effects (r : Rules) (a : AccountId) (x : UpdatePool) :
    (updatePool r a x).Within Effects.tables := by
  unfold updatePool; effects

theorem updatePlan_spec {r s a x p} (h : updatePlan r s a x = some p) :
    s.pools x.pool = some p.record ∧ updateChecks r s a x p.record p.successor = true := by
  unfold updatePlan at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨_, _, _, _, _, _, record, hr, successor, _, h⟩ := h
  by_cases c : updateChecks r s a x record successor = true
  · simp only [c, if_true, Option.some.injEq] at h
    subst h
    exact ⟨hr, c⟩
  · simp [c] at h

/-- Only the registered owner moves the book, and only from the exact expected head. -/
theorem updatePool_owner {r a x w w'} (h : (updatePool r a x).run w = .ok ((), w')) :
    ∃ record, w.fam.pools x.pool = some record ∧ record.owner = a ∧ record.head = x.expected := by
  obtain ⟨p, hp, rfl⟩ := (updatePool_ok ..).1 h
  obtain ⟨hr, c⟩ := updatePlan_spec hp
  simp only [updateChecks, Bool.and_eq_true, beq_iff_eq, and_assoc] at c
  obtain ⟨_, _, owner, _, head, _⟩ := c
  exact ⟨p.record, hr, owner, head⟩

/-- No update while a registered bundle holds the pool. -/
theorem updatePool_refused_while_held {r a x w} (held : (w.fam.headLocks x.pool).isSome) :
    (updatePool r a x).run w = .error .policy := by
  have none : updatePlan r w.fam a x = none := by
    cases hp : updatePlan r w.fam a x with
    | none => rfl
    | some p =>
      have c := (updatePlan_spec hp).2
      simp only [updateChecks, Bool.and_eq_true, Option.isNone_iff_eq_none, and_assoc] at c
      obtain ⟨_, _, _, _, _, free, _⟩ := c
      simp [free] at held
  simp [updatePool, none, expect, Prog.run]

/-- An update takes the head's only successor slot: the transition from the old epoch was free and
is now recorded. -/
theorem updatePool_one_successor {r a x w w'} (h : (updatePool r a x).run w = .ok ((), w')) :
    ∃ old, w.fam.transitions (x.pool, old.epoch) = none ∧ old = x.expected ∧
      (w'.fam.transitions (x.pool, old.epoch)).isSome := by
  obtain ⟨p, hp, rfl⟩ := (updatePool_ok ..).1 h
  obtain ⟨_, c⟩ := updatePlan_spec hp
  simp only [updateChecks, Bool.and_eq_true, beq_iff_eq, Option.isNone_iff_eq_none, and_assoc] at c
  obtain ⟨_, _, _, _, head, _, _, free⟩ := c
  exact ⟨p.record.head, free, head, by simp [updateAfter, putRow]⟩

end Iroha.Isi.PrivateSwap
