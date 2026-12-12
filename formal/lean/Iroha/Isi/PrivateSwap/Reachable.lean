import Iroha.Isi.PrivateSwap.Commit

/-!
# Every reachable swap state

Over any sequence of the five instructions, by any signers, a recorded head transition is never
removed or replaced, so each head epoch of a swap pool has at most one successor whether the
liquidity provider or a settlement took it; and a spent nullifier keeps the finalization reference
of the leg that spent it.
-/

namespace Iroha.Isi.PrivateSwap

open Iroha.Isi.Privacy (putRow)

/-- A completion plans its legs against the current tables, and the swap pool's predecessor head
has a free successor slot. -/
theorem commitPlan_completed {r s x c legs receipt digest keys pool ordinal body}
    (h : commitPlan r s x = some (.completed c legs receipt digest keys pool ordinal body)) :
    (∃ height, planLegs r s receipt.barrier height digest = some legs) ∧
      s.transitions (receipt.barrier.swap.pool, receipt.barrier.swap.predecessor.epoch) = none := by
  unfold commitPlan at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨_, _, pos, _, registration, _, ordinal', _, keys', _, body', _, h⟩ := h
  split at h
  · cases h
  · split at h
    · split at h <;> cases h
    · simp only [Option.bind_eq_some_iff] at h
      obtain ⟨successor, _, digest', _, legs', hl, pool', _, h⟩ := h
      split at h <;>
      · split at h
        · rename_i gates
          cases h
          simp only [completionGates, Bool.and_eq_true, Option.isNone_iff_eq_none, and_assoc] at gates
          exact ⟨⟨_, hl⟩, gates.2.2.2.2.1⟩
        · cases h

/-- A planned leg spends only unspent nullifiers. -/
theorem planLeg_unspent {r s b height digest d i l} (h : planLeg r s b height digest d i = some l) :
    ∀ k ∈ l.nullifiers, s.nullifiers k = none := by
  unfold planLeg at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨key, _, g, _, p, _, next, _, h⟩ := h
  split at h
  · cases h
  · rename_i vacant
    cases h
    intro k hk
    obtain ⟨n, hn, rfl⟩ := List.mem_map.1 hk
    simp only [Bool.or_eq_true, not_or, List.any_eq_true, not_exists, not_and] at vacant
    simpa using vacant.1.2 n hn

private theorem planned_mem {α β : Type} {f : α → Option β} {xs : List α} {ys : List β}
    (h : xs.mapM f = some ys) {y : β} (hy : y ∈ ys) : ∃ x ∈ xs, f x = some y := by
  induction xs generalizing ys with
  | nil => simp at h; subst h; cases hy
  | cons x xs ih =>
    simp only [List.mapM_cons, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def,
      Option.some.injEq] at h
    obtain ⟨b, hb, bs, hbs, rfl⟩ := h
    rcases List.mem_cons.1 hy with rfl | hy
    · exact ⟨x, List.mem_cons_self, hb⟩
    · obtain ⟨z, hz, e⟩ := ih hbs hy
      exact ⟨z, List.mem_cons_of_mem _ hz, e⟩

theorem planLegs_unspent {r s b height digest legs} (h : planLegs r s b height digest = some legs) :
    ∀ l ∈ legs, ∀ k ∈ l.nullifiers, s.nullifiers k = none := by
  unfold planLegs at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨planned, hm, h⟩ := h
  split at h
  · cases h
    intro l hl
    obtain ⟨⟨d, i⟩, _, hd⟩ := planned_mem hm hl
    exact planLeg_unspent hd
  · cases h

/-- Publishing legs that do not spend `k` keeps its reference. -/
theorem publish_keeps {r : Rules} {k : Iroha.Isi.Privacy.Settlement.PoolKey × Nat} {ref : Ref} :
    ∀ {legs : List Leg} {s : State}, (∀ l ∈ legs, k ∉ l.nullifiers) → s.nullifiers k = some ref →
      (legs.foldl (publish r) s).nullifiers k = some ref
  | [], _, _, h => h
  | l :: legs, s, fresh, h => by
    rw [List.foldl_cons]
    refine publish_keeps (fun l' m => fresh l' (List.mem_cons_of_mem _ m)) ?_
    have out : k ∉ l.nullifiers := fresh l List.mem_cons_self
    simp [publish, out, h]

/-- The states reachable from `start` by the five instructions, each by any signer. -/
inductive Reachable (r : Rules) (start : World State) : World State → Prop
  | initial : Reachable r start start
  | pool : Reachable r start w → (registerPool r a x).run w = .ok ((), v) → Reachable r start v
  | update : Reachable r start w → (updatePool r a u).run w = .ok ((), v) → Reachable r start v
  | prepare : Reachable r start w → (registerPrepare r a b).run w = .ok ((), v) → Reachable r start v
  | commit : Reachable r start w → (recordCommit r a c).run w = .ok ((), v) → Reachable r start v
  | release : Reachable r start w → (releaseExpired r a bundle prepared).run w = .ok ((), v) →
      Reachable r start v

/-- A recorded transition stays recorded, unchanged: each head epoch has one successor forever. -/
theorem reachable_transition_immutable {r start v k t} (h : Reachable r start v)
    (recorded : start.fam.transitions k = some t) : v.fam.transitions k = some t := by
  induction h with
  | initial => exact recorded
  | pool _ he hi =>
    obtain ⟨p, _, rfl⟩ := (registerPool_ok ..).1 he
    exact hi
  | @update w _ u _ _ he hi =>
    obtain ⟨p, hp, rfl⟩ := (updatePool_ok ..).1 he
    have c := (updatePlan_spec hp).2
    simp only [updateChecks, Bool.and_eq_true, Option.isNone_iff_eq_none, and_assoc] at c
    obtain ⟨-, -, -, -, -, -, -, free⟩ := c
    have ne : k ≠ (u.pool, p.record.head.epoch) := by
      rintro rfl
      rw [free] at hi
      cases hi
    show putRow w.fam.transitions _ _ k = some t
    simp [putRow, ne, hi]
  | prepare _ he hi => rw [(registerPrepare_no_settlement he).2.2.2.2.2.2]; exact hi
  | @commit w _ _ _ _ he hi =>
    obtain ⟨p, hp, rfl⟩ := (recordCommit_ok ..).1 he
    cases p with
    | recorded => exact hi
    | completed _ _ receipt =>
      have free := (commitPlan_completed hp).2
      have ne : k ≠ (receipt.barrier.swap.pool, receipt.barrier.swap.predecessor.epoch) := by
        rintro rfl
        rw [free] at hi
        cases hi
      show putRow w.fam.transitions _ _ k = some t
      simp [putRow, ne, hi]
  | release _ he hi => rw [(releaseExpired_moves_nothing he).2.2.2.2.2.2]; exact hi

/-- A spent nullifier keeps the reference of the leg that spent it: no instruction re-spends or
clears it. -/
theorem reachable_nullifier_immutable {r start v k ref} (h : Reachable r start v)
    (spent : start.fam.nullifiers k = some ref) : v.fam.nullifiers k = some ref := by
  induction h with
  | initial => exact spent
  | pool _ he hi =>
    obtain ⟨p, _, rfl⟩ := (registerPool_ok ..).1 he
    exact hi
  | update _ he hi =>
    obtain ⟨p, _, rfl⟩ := (updatePool_ok ..).1 he
    exact hi
  | prepare _ he hi => rw [(registerPrepare_no_settlement he).2.2.1]; exact hi
  | @commit w _ _ _ _ he hi =>
    obtain ⟨p, hp, rfl⟩ := (recordCommit_ok ..).1 he
    cases p with
    | recorded => exact hi
    | completed _ legs =>
      obtain ⟨⟨_, hl⟩, _⟩ := commitPlan_completed hp
      have unspent := planLegs_unspent hl
      show (legs.foldl (publish r) w.fam).nullifiers k = some ref
      exact publish_keeps (fun l m mk => by rw [unspent l m k mk] at hi; cases hi) hi
  | release _ he hi => rw [(releaseExpired_moves_nothing he).2.2.1]; exact hi

/-- Every transition recorded and every nullifier spent in `start` is unchanged in `v`. -/
def Kept (start v : World State) : Prop :=
  (∀ k t, start.fam.transitions k = some t → v.fam.transitions k = some t) ∧
    ∀ n ref, start.fam.nullifiers n = some ref → v.fam.nullifiers n = some ref

theorem reachable_kept {r start v} (h : Reachable r start v) : Kept start v :=
  ⟨fun _ _ => reachable_transition_immutable h, fun _ _ => reachable_nullifier_immutable h⟩

/-- A pool registration from a reachable state keeps every transition and spent nullifier. -/
theorem reachable_pool {r start w v a x} (hr : Reachable r start w)
    (h : (registerPool r a x).run w = .ok ((), v)) : Kept start v := reachable_kept (.pool hr h)

/-- A book update from a reachable state keeps every transition and spent nullifier. -/
theorem reachable_update {r start w v a u} (hr : Reachable r start w)
    (h : (updatePool r a u).run w = .ok ((), v)) : Kept start v := reachable_kept (.update hr h)

/-- A priced registration from a reachable state keeps every transition and spent nullifier. -/
theorem reachable_prepare {r start w v a b} (hr : Reachable r start w)
    (h : (registerPrepare r a b).run w = .ok ((), v)) : Kept start v := reachable_kept (.prepare hr h)

/-- A Commit record from a reachable state keeps every transition and spent nullifier. -/
theorem reachable_commit {r start w v a c} (hr : Reachable r start w)
    (h : (recordCommit r a c).run w = .ok ((), v)) : Kept start v := reachable_kept (.commit hr h)

/-- A release from a reachable state keeps every transition and spent nullifier. -/
theorem reachable_release {r start w v a bundle prepared} (hr : Reachable r start w)
    (h : (releaseExpired r a bundle prepared).run w = .ok ((), v)) : Kept start v :=
  reachable_kept (.release hr h)

end Iroha.Isi.PrivateSwap
