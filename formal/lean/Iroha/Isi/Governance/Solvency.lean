import Iroha.Isi.Governance.CitizenReferenda
import Iroha.Isi.Governance.LockCatalog

/-!
# Bonds and locks stay covered by custody

`owed k` is what the public governance tables promise out of one balance `k`: citizenship bonds
escrowed there, locked amounts escrowed there, and slashed amounts held there that a restitution
may still call back. Bond escrow, citizenship escrow and slash receiver may coincide, as they do in
the default configuration. Over every sequence of these instructions, deferred penalties, unlocks
and other activity that leaves the tables alone, `owed k` never exceeds the balance.

Two assumptions are stated, not proved: `Kernel.Keeps` (the asset family resolves the requested
partitions and settles no maintenance charge out of `k`), and `custodian`: the account of `k` does
not itself sign a bond. Nothing in the handlers enforces the second one; see the findings.
-/

namespace Iroha.Isi.Governance.Public
variable {P : Type}

def lockOwed (k : AssetKey) (l : Lock) : Nat :=
  (if l.custody.escrow = k then l.amount else 0) +
  (if l.custody.receiver = k then l.slashed else 0)

def citizenOwed (k : AssetKey) (s : State P) : Nat :=
  if citizenKey s = k then s.citizens.sum (fun _ c => c.amount) else 0

def owed (k : AssetKey) (s : State P) : Nat :=
  citizenOwed k s + s.locks.sum (fun _ l => lockOwed k l)

theorem citizenOwed_congr {k : AssetKey} {s s' : State P} (hc : s'.citizens = s.citizens)
    (hg : s'.cfg = s.cfg) : citizenOwed k s' = citizenOwed k s := by
  unfold citizenOwed citizenKey; rw [hc, hg]

structure Inv (k : AssetKey) (w : World (State P)) : Prop where
  citizens : w.fam.citizens.Keyed
  locks : w.fam.locks.Keyed
  covered : owed k w.fam ≤ w.ledger.amount k

/-- Steps of the public governance family around custody balance `k`. -/
inductive Step (K : Kernel P) (n : Names) (k : AssetKey) : World (State P) → World (State P) → Prop
  | register (custodian : o ≠ k.account) : (RegisterCitizen.exec K a o q).run w = .ok ((), w') →
      Step K n k w w'
  | unregister : (UnregisterCitizen.exec K a o).run w = .ok ((), w') → Step K n k w w'
  | cast (custodian : a ≠ k.account) : (CastPlainBallot.exec K n a b).run w = .ok ((), w') →
      Step K n k w w'
  | update (custodian : a ≠ k.account) : (UpdatePlainConviction.exec K n a b).run w = .ok ((), w') →
      Step K n k w w'
  | create : (CreateCitizenReferendum.exec n a d).run w = .ok ((), w') → Step K n k w w'
  | citizenCast (custodian : a ≠ k.account) : (CitizenCast.exec K n a b).run w = .ok ((), w') →
      Step K n k w w'
  | citizenUpdate (custodian : a ≠ k.account) :
      (CitizenUpdate.exec K n a b).run w = .ok ((), w') → Step K n k w w'
  | slash : (SlashGovernanceLock.exec K n a r o q reason).run w = .ok ((), w') → Step K n k w w'
  | penalty : (Slash.apply K n r o q reason).run w = .ok ((), w') → Step K n k w w'
  | restitute : (RestituteGovernanceLock.exec K n a r o q reason).run w = .ok ((), w') →
      Step K n k w w'
  | unlock : (Unlock.apply K r o).run w = .ok ((), w') → Step K n k w w'
  /-- Blocks, referenda, other instructions: custody tables kept, balance not debited. -/
  | other : w'.fam.citizens = w.fam.citizens → w'.fam.locks = w.fam.locks →
      w'.fam.cfg = w.fam.cfg → w.ledger.amount k ≤ w'.ledger.amount k → Step K n k w w'

theorem sum_citizens_set (s : State P) (h : s.citizens.Keyed) (o : AccountId) (c : Citizen) :
    (s.citizens.set o c).sum (fun _ c => c.amount) + bonded s o =
      s.citizens.sum (fun _ c => c.amount) + c.amount := Table.sum_set _ h o c

theorem sum_locks_set {s : State P} (h : s.locks.Keyed) (k : AssetKey) {x} {l : Lock}
    (hg : s.locks.get x = some l) (l' : Lock) :
    (s.locks.set x l').sum (fun _ l => lockOwed k l) + lockOwed k l =
      s.locks.sum (fun _ l => lockOwed k l) + lockOwed k l' := by
  have := Table.sum_set (fun _ l => lockOwed k l) h x l'
  simpa [Table.at', hg] using this

theorem inv_register {K : Kernel P} {k a o q w w'} (hK : K.Keeps k) (hi : Inv k w)
    (hc : o ≠ k.account) (h : (RegisterCitizen.exec K a o q).run w = .ok ((), w')) :
    Inv k w' := by
  obtain ⟨hg, hb⟩ := (RegisterCitizen.ok_iff ..).1 h
  have hle : bonded w.fam o ≤ q := by
    have := hg _ (show ((checkedSub q (bonded w.fam o)).isSome, Err.arithmetic) ∈ _ from
      by simp [RegisterCitizen.checks])
    obtain ⟨v, hv⟩ := Option.isSome_iff_exists.1 this
    exact (checkedSub_eq_some.1 hv).1
  have hsum : (w.fam.citizens.set o
      ⟨q, ((w.fam.citizens.get o).map Citizen.bondedHeight).getD w.fam.height⟩).sum
        (fun _ c => c.amount) + bonded w.fam o = w.fam.citizens.sum (fun _ c => c.amount) + q :=
    sum_citizens_set w.fam hi.citizens o
      ⟨q, ((w.fam.citizens.get o).map Citizen.bondedHeight).getD w.fam.height⟩
  have hcov := hi.covered
  unfold owed citizenOwed at hcov
  rcases hb with ⟨hz, rfl⟩ | ⟨hz, _, pol, l, hp, rfl⟩
  · refine ⟨Table.keyed_set hi.citizens _ _, hi.locks, ?_⟩
    unfold owed citizenOwed
    simp only [RegisterCitizen.recorded, citizenKey] at hcov ⊢
    split <;> simp_all <;> omega
  · refine ⟨Table.keyed_set hi.citizens _ _, hi.locks, ?_⟩
    have hcust := hp.custody hK
    have hs : k ≠ ownerKey w.fam o := fun e => hc (by rw [e]; rfl)
    unfold owed citizenOwed
    simp only [RegisterCitizen.recorded, citizenKey] at hcov ⊢
    simp only [debited, hs, and_false, if_false, Nat.add_zero, credited, citizenKey] at hcust
    by_cases he : (⟨w.fam.cfg.citizenEscrow, w.fam.cfg.citizenAsset, .global⟩ : AssetKey) = k
    · have hne : ownerKey w.fam o ≠ k := fun e => hs e.symm
      simp only [he, ne_eq, hne, not_false_eq_true, and_self, if_true] at hcust hcov ⊢
      omega
    · simp only [he, if_false] at hcov ⊢
      omega

theorem inv_unregister {K : Kernel P} {k a o w w'} (hK : K.Keeps k) (hi : Inv k w)
    (h : (UnregisterCitizen.exec K a o).run w = .ok ((), w')) : Inv k w' := by
  obtain ⟨_, pol, l, hp, rfl⟩ := (UnregisterCitizen.ok_iff ..).1 h
  refine ⟨Table.keyed_del hi.citizens _, hi.locks, ?_⟩
  have hsum : (w.fam.citizens.del o).sum (fun _ c => c.amount) + bonded w.fam o =
      w.fam.citizens.sum (fun _ c => c.amount) := Table.sum_del _ hi.citizens o
  have hcov := hi.covered
  have hcust := hp.custody hK
  unfold owed citizenOwed at hcov ⊢
  simp only [UnregisterCitizen.removed, citizenKey, debited] at hcov hcust ⊢
  by_cases he : (⟨w.fam.cfg.citizenEscrow, w.fam.cfg.citizenAsset, .global⟩ : AssetKey) = k
  · simp only [he, if_true, and_true] at hcov hcust ⊢
    split at hcust <;> omega
  · have : ¬ k = ⟨w.fam.cfg.citizenEscrow, w.fam.cfg.citizenAsset, .global⟩ := fun e => he e.symm
    simp only [he, this, and_false, if_false] at hcov hcust ⊢
    omega

/-- A custody movement between a lock's escrow and receiver, or out of escrow, that the lock's
liability follows. -/
theorem inv_lock {k} {x : RefId × AccountId} {l l' : Lock} {w w' : World (State P)}
    (hi : Inv k w) (hg : w.fam.locks.get x = some l)
    (hcit : w'.fam.citizens = w.fam.citizens) (hcfg : w'.fam.cfg = w.fam.cfg)
    (hlocks : w'.fam.locks = w.fam.locks.set x l')
    (hbal : w.ledger.amount k + lockOwed k l' ≤ w'.ledger.amount k + lockOwed k l) :
    Inv k w' := by
  refine ⟨hcit ▸ hi.citizens, hlocks ▸ Table.keyed_set hi.locks _ _, ?_⟩
  have hs := sum_locks_set hi.locks k hg l'
  have hcov := hi.covered
  unfold owed at hcov ⊢
  rw [citizenOwed_congr hcit hcfg, hlocks]
  omega

theorem inv_penalty {K : Kernel P} {n : Names} {k r o q reason w w'} (hK : K.Keeps k) (hi : Inv k w)
    (h : (Slash.apply K n r o q reason).run w = .ok ((), w')) : Inv k w' := by
  obtain ⟨l, hl, hc, pol, m, hp, rfl⟩ := (Slash.apply_ok ..).1 h
  have hb := of_decide_eq_true (hc (decide (q ≤ l.amount), .policy) (by simp [Slash.lockChecks]))
  refine inv_lock hi hl rfl rfl rfl ?_
  have hcust := hp.custody hK
  unfold credited debited at hcust
  unfold lockOwed
  by_cases he : l.custody.escrow = k <;> by_cases hr : l.custody.receiver = k <;>
    simp [he, hr, @eq_comm _ k] at hcust ⊢ <;> omega

theorem inv_restitute {K : Kernel P} {n : Names} {k r o q reason w w'} (hK : K.Keeps k)
    (hi : Inv k w) (h : (Restitute.apply K n r o q reason).run w = .ok ((), w')) : Inv k w' := by
  obtain ⟨l, hl, hc, pol, m, hp, rfl⟩ := (Restitute.apply_ok ..).1 h
  have hb := of_decide_eq_true (hc (decide (q ≤ l.slashed), .policy)
    (by simp [Restitute.lockChecks]))
  refine inv_lock hi hl rfl rfl rfl ?_
  have hcust := hp.custody hK
  unfold credited debited at hcust
  unfold lockOwed
  by_cases he : l.custody.escrow = k <;> by_cases hr : l.custody.receiver = k <;>
    simp [he, hr, @eq_comm _ k] at hcust ⊢ <;> omega

theorem valid_escrow {l : Lock} {p : Policy} (h : l.valid p = true) :
    l.custody.escrow = ⟨p.bondEscrow, p.asset, .global⟩ := by
  simp only [Lock.valid, Bool.and_eq_true, beq_iff_eq] at h
  obtain ⟨⟨⟨⟨⟨⟨_, ha⟩, hb⟩, _⟩, _⟩, _⟩, _⟩ := h
  simp only [Custody.escrow, ha, hb]

/-- The liability of the position a ballot leaves behind. -/
theorem position_owed {act : Action} {p : Policy} {s : State P} {a : AccountId} {b : Ballot}
    (k : AssetKey) (hact : actionOk act p s a b (direction act s a b) = true)
    (hle : lockAmount s b.rid a ≤ b.amount) :
    lockOwed k (position act a b s p) = Table.at' (fun _ l => lockOwed k l) s.locks (b.rid, a)
      + (if (⟨p.bondEscrow, p.asset, .global⟩ : AssetKey) = k then
          b.amount - lockAmount s b.rid a else 0) := by
  unfold actionOk at hact
  cases hg : s.locks.get (b.rid, a) with
  | none =>
    simp only [lockOwed, position, hg, Custody.escrow, Custody.receiver, Option.map_none,
      Option.getD_none, ite_self, Nat.add_zero, Table.at', lockAmount, Nat.sub_zero, Nat.zero_add]
  | some l =>
    rw [hg] at hact
    cases act with
    | cast => cases hact
    | update =>
      simp only [Bool.and_eq_true, beq_iff_eq] at hact
      obtain ⟨⟨⟨⟨⟨hval, _⟩, _⟩, hsl⟩, _⟩, _⟩ := hact
      have hcus := valid_escrow hval
      simp only [Custody.escrow] at hcus
      have hle' : l.amount ≤ b.amount := by simpa [lockAmount, hg] using hle
      simp only [lockOwed, position, hg, hsl, Custody.receiver, Option.map_some,
        Option.getD_some, ite_self, Nat.add_zero, Table.at', lockAmount, Custody.escrow, hcus]
      by_cases he : (⟨p.bondEscrow, p.asset, .global⟩ : AssetKey) = k
      · simp only [he, if_true]; omega
      · simp only [he, if_false]

/-- Placing or extending a position escrows exactly the increase of its amount. -/
theorem inv_vote {K : Kernel P} {n r act k a b w w'} (hK : K.Keeps k) (hi : Inv k w)
    (hc : a ≠ k.account) (h : (vote K n r act a b).run w = .ok ((), w')) : Inv k w' := by
  obtain ⟨_, f, p, hf, hp, hv⟩ := (vote_ok ..).1 h
  obtain ⟨f', p', hf', hp', hk, _⟩ := vote_policy h
  obtain rfl : p' = p := Option.some.inj (hp'.symm.trans hp)
  have hle : lockAmount w.fam b.rid a ≤ b.amount := by
    have := hk _ (show ((checkedSub b.amount (lockAmount w.fam b.rid a)).isSome, Err.arithmetic) ∈ _
      from by simp [policyChecks])
    obtain ⟨v, hv⟩ := Option.isSome_iff_exists.1 this
    exact (checkedSub_eq_some.1 hv).1
  have hact := hk _ (show (actionOk act p' w.fam a b (direction act w.fam a b), Err.alreadyExists)
    ∈ _ from by simp [policyChecks])
  have hnew := position_owed k hact hle
  have hcov := hi.covered
  unfold owed at hcov
  have hpos : ∀ pol : P, position act a b { w.fam with pol := pol } p' =
      position act a b w.fam p' := fun pol => by cases act <;> rfl
  have hset := Table.sum_set (fun _ l => lockOwed k l) hi.locks (b.rid, a)
    (position act a b w.fam p')
  have hn := hnew
  rcases hv with ⟨hz, rfl⟩ | ⟨hz, _, pol, l, hpd, rfl⟩
  · refine ⟨hi.citizens, Table.keyed_set hi.locks _ _, ?_⟩
    show citizenOwed k w.fam + (w.fam.locks.set (b.rid, a) (position act a b w.fam p')).sum
      (fun _ l => lockOwed k l) ≤ w.ledger.amount k
    split at hn <;> omega
  · refine ⟨hi.citizens, Table.keyed_set hi.locks _ _, ?_⟩
    have hcust := hpd.custody hK
    have hs : ¬ k = ⟨a, p'.asset, .global⟩ := fun e => hc (by rw [e])
    show citizenOwed k w.fam + (w.fam.locks.set (b.rid, a) (position act a b
      { w.fam with pol := pol } p')).sum (fun _ l => lockOwed k l) ≤ l.amount k
    rw [hpos]
    simp only [debited, hs, and_false, if_false, Nat.add_zero, credited] at hcust
    by_cases he : (⟨p'.bondEscrow, p'.asset, .global⟩ : AssetKey) = k
    · have hne : ¬ (⟨a, p'.asset, .global⟩ : AssetKey) = k := fun e => hs e.symm
      simp only [he, ne_eq, hne, not_false_eq_true, and_self, if_true] at hcust hn
      omega
    · simp only [he, if_false] at hn
      omega

theorem inv_unlock {K : Kernel P} {k r o w w'} (hK : K.Keeps k) (hi : Inv k w)
    (h : (Unlock.apply K r o).run w = .ok ((), w')) : Inv k w' := by
  obtain ⟨l, hl, _, hu⟩ := (Unlock.apply_ok ..).1 h
  have hd := Table.sum_del (fun _ l => lockOwed k l) hi.locks (r, o)
  have hat : Table.at' (fun _ l => lockOwed k l) w.fam.locks (r, o) = lockOwed k l := by
    simp [Table.at', hl]
  have hcov := hi.covered
  unfold owed at hcov
  rcases hu with ⟨_, rfl⟩ | ⟨_, pol, m, hp, rfl⟩
  · refine ⟨hi.citizens, Table.keyed_del hi.locks _, ?_⟩
    show citizenOwed k w.fam + (w.fam.locks.del (r, o)).sum (fun _ l => lockOwed k l) ≤
      w.ledger.amount k
    omega
  · refine ⟨hi.citizens, Table.keyed_del hi.locks _, ?_⟩
    have hcust := hp.custody hK
    show citizenOwed k w.fam + (w.fam.locks.del (r, o)).sum (fun _ l => lockOwed k l) ≤ m.amount k
    simp only [debited] at hcust
    by_cases he : l.custody.escrow = k
    · have hge : l.amount ≤ lockOwed k l := by unfold lockOwed; rw [if_pos he]; omega
      simp only [he, and_true] at hcust
      split at hcust <;> omega
    · have : ¬ k = l.custody.escrow := fun e => he e.symm
      simp only [this, and_false, if_false] at hcust
      omega

theorem step_inv {K : Kernel P} {n k w w'} (hK : K.Keeps k) (hi : Inv k w)
    (h : Step K n k w w') : Inv k w' := by
  cases h with
  | register hc h => exact inv_register hK hi hc h
  | unregister h => exact inv_unregister hK hi h
  | cast hc h => exact inv_vote hK hi hc h
  | update hc h => exact inv_vote hK hi hc h
  | create h =>
    obtain ⟨_, rfl⟩ := (CreateCitizenReferendum.ok_iff ..).1 h
    exact ⟨hi.citizens, hi.locks, hi.covered⟩
  | citizenCast hc h => exact inv_vote hK hi hc (routed_run .. ▸ h)
  | citizenUpdate hc h => exact inv_vote hK hi hc (routed_run .. ▸ h)
  | penalty h => exact inv_penalty hK hi h
  | unlock h => exact inv_unlock hK hi h
  | slash h =>
    obtain ⟨_, hr⟩ := (SlashGovernanceLock.ok_iff ..).1 h
    exact inv_penalty hK hi ((Slash.apply_ok ..).2 hr)
  | restitute h =>
    obtain ⟨_, hr⟩ := (RestituteGovernanceLock.ok_iff ..).1 h
    exact inv_restitute hK hi ((Restitute.apply_ok ..).2 hr)
  | other hc hl hg hb =>
    refine ⟨hc ▸ hi.citizens, hl ▸ hi.locks, ?_⟩
    have := hi.covered
    unfold owed at this ⊢
    rw [citizenOwed_congr hc hg, hl]
    omega

inductive Reachable (K : Kernel P) (n : Names) (k : AssetKey) (start : World (State P)) :
    World (State P) → Prop
  | start : Reachable K n k start start
  | step : Reachable K n k start w → Step K n k w w' → Reachable K n k start w'

/-- Every reachable state covers every bond, lock and restitutable slash out of custody. -/
theorem reachable_covered {K : Kernel P} {n k start w} (hK : K.Keeps k) (hi : Inv k start)
    (h : Reachable K n k start w) : Inv k w := by
  induction h with
  | start => exact hi
  | step _ hs ih => exact step_inv hK ih hs

end Iroha.Isi.Governance.Public
