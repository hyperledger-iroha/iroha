import Iroha.Isi.Soracloud.HfBase

/-!
# Window settlement

`expire_hf_shared_lease_members_except`, `reconcile_hf_shared_lease_queued_window` and the expiry
step every shared-lease handler runs first. `none` refuses the instruction.
-/

namespace Iroha.Isi.Soracloud.Hf

def markLeft (t : Nat) (m : Member) : Member :=
  { m with active := false, updatedAt := t, lastCharge := 0 }

def expires (pool : Nat) (keep : Option AccountId) (m : Member) : Bool :=
  m.pool == pool && m.active && keep != some m.account

def expireList (ms : List Member) (pool : Nat) (keep : Option AccountId) (t : Nat) : List Member :=
  ms.map fun m => if expires pool keep m then markLeft t m else m

/-- `expire_hf_shared_lease_members_except`. -/
def expireMembers (s : State) (pool : Nat) (keep : Option AccountId) (t : Nat) : Option State :=
  if s.hf.members.all (fun m => !expires pool keep m || (markLeft t m).valid) then
    some (setHf s { s.hf with members := expireList s.hf.members pool keep t })
  else none

def failedPool (p : Pool) (q : Queued) : Pool :=
  { p with asset := q.asset, fee := q.fee, started := q.started, expires := q.expires, members := 0
           status := .expired, queued := none }
def activatedPool (p : Pool) (q : Queued) : Pool :=
  { p with asset := q.asset, fee := q.fee, started := q.started, expires := q.expires, members := 1
           status := .active, queued := none }
def activatedSponsor (m : Member) (q : Queued) (now : Nat) : Member :=
  bindTargets { m with joinedAt := q.started, updatedAt := now, lastCharge := 0 } q.service q.apartment

/-- `reconcile_hf_shared_lease_queued_window`: the inner `none` means no queued window. -/
def reconcileQueue (s : State) (p : Pool) (src : Source) : Option (Option (State × Pool)) :=
  match p.queued with
  | none => some none
  | some q =>
    if !(p.valid && src.valid && src.id == p.source) then none else
    match getMember s.hf.members p.id q.sponsor with
    | none => none
    | some m =>
      if !m.active then none
      else if q.expires ≤ s.env.nowMs then do
        let s1 ← expireMembers s p.id none s.env.nowMs
        let n ← s.next
        if (failedPool p q).valid then
          some (some ((s1.putPool (failedPool p q)).logHf
            ⟨n, .activationFailed, p.id, q.sponsor, s.env.nowMs, 0, 0⟩, failedPool p q))
        else none
      else do
        let n ← s.next
        let s1 ← expireMembers s p.id (some q.sponsor) q.started
        if (activatedSponsor m q s.env.nowMs).valid ∧
            ({ src with updatedAt := s.env.nowMs } : Source).valid ∧ (activatedPool p q).valid then
          some (some ((((s1.putMember (activatedSponsor m q s.env.nowMs)).putSource
            { src with updatedAt := s.env.nowMs }).putPool (activatedPool p q)).logHf
            ⟨n, .activate, p.id, q.sponsor, s.env.nowMs, 1, 0⟩, activatedPool p q))
        else none

def closedPool (p : Pool) : Pool := { p with members := 0, status := .expired }

/-- Settle an elapsed window: activate or fail its queued successor, or expire it. -/
def settle (s : State) (p : Pool) (src : Source) : Option (State × Pool) :=
  if p.expires ≤ s.env.nowMs ∧ p.status ≠ .expired then
    match reconcileQueue s p src with
    | none => none
    | some (some r) => some r
    | some none => do
      let s1 ← expireMembers s p.id none s.env.nowMs
      if (closedPool p).valid then some (s1.putPool (closedPool p), closedPool p) else none
  else some (s, p)

/-! ## Counting -/

theorem expireList_key (pool keep t) (m : Member) :
    memberKey (if expires pool keep m then markLeft t m else m) = memberKey m := by
  split <;> rfl

theorem expireList_unique {ms : List Member} (h : KeysUnique ms) (pool keep t) :
    KeysUnique (expireList ms pool keep t) := by
  unfold KeysUnique expireList
  rw [List.map_map]
  have : (memberKey ∘ fun m => if expires pool keep m then markLeft t m else m) = memberKey :=
    funext fun m => expireList_key pool keep t m
  rw [this]; exact h

theorem expireList_get (ms : List Member) (pool keep t p a) :
    getMember (expireList ms pool keep t) p a =
      (getMember ms p a).map fun m => if expires pool keep m then markLeft t m else m := by
  unfold getMember expireList
  rw [List.find?_map]
  congr 1
  refine congrArg (List.find? · ms) (funext fun m => ?_)
  simp only [Function.comp, expireList_key]

theorem count_expire_other (ms : List Member) (pool keep t) {p : Nat} (h : p ≠ pool) :
    count (expireList ms pool keep t) p = count ms p := by
  induction ms with
  | nil => rfl
  | cons m ms ih =>
    show count ((if expires pool keep m then markLeft t m else m) :: expireList ms pool keep t) p = _
    rw [count_cons, count_cons, ih]
    congr 1
    by_cases he : expires pool keep m = true
    · simp only [he, if_true]
      have hp : m.pool = pool := by
        simp only [expires, Bool.and_eq_true, beq_iff_eq] at he; exact he.1.1
      simp [markLeft, hp, Ne.symm h]
    · simp only [he, if_false, Bool.false_eq_true]

theorem count_expire_all (ms : List Member) (pool t) : count (expireList ms pool none t) pool = 0 := by
  induction ms with
  | nil => rfl
  | cons m ms ih =>
    show count ((if expires pool none m then markLeft t m else m) :: expireList ms pool none t) pool = 0
    rw [count_cons, ih]
    by_cases he : expires pool none m = true
    · simp [he, markLeft]
    · simp only [he, if_false, Bool.false_eq_true]
      have : ¬ (m.pool = pool ∧ m.active = true) := by
        intro hc; exact he (by simp [expires, hc.1, hc.2])
      simp [this]

theorem count_expire_erase (ms : List Member) (pool a t) :
    count (eraseMember (expireList ms pool (some a) t) (pool, a)) pool = 0 := by
  induction ms with
  | nil => rfl
  | cons m ms ih =>
    show count (eraseMember ((if expires pool (some a) m then markLeft t m else m) ::
      expireList ms pool (some a) t) (pool, a)) pool = 0
    generalize hx : (if expires pool (some a) m then markLeft t m else m) = x
    have hkey : memberKey x = memberKey m := hx ▸ expireList_key pool (some a) t m
    by_cases hk : memberKey x = (pool, a)
    · have : eraseMember (x :: expireList ms pool (some a) t) (pool, a) =
          eraseMember (expireList ms pool (some a) t) (pool, a) := by
        unfold eraseMember; rw [List.filter_cons_of_neg (by simp [hk])]
      rw [this]; exact ih
    · have : eraseMember (x :: expireList ms pool (some a) t) (pool, a) =
          x :: eraseMember (expireList ms pool (some a) t) (pool, a) := by
        unfold eraseMember; rw [List.filter_cons_of_pos (by simp [hk])]
      rw [this, count_cons, ih]
      have : ¬ (x.pool = pool ∧ x.active = true) := by
        rintro ⟨h1, h2⟩
        by_cases he : expires pool (some a) m = true
        · rw [if_pos he] at hx; subst hx; simp [markLeft] at h2
        · rw [if_neg he] at hx; subst hx
          refine he ?_
          simp only [expires, h1, h2, beq_self_eq_true, Bool.true_and, bne_iff_ne, ne_eq,
            Option.some.injEq]
          intro hc
          exact hk (by simp [memberKey, h1, hc])
      simp [this]

theorem count_put (ms : List Member) (m : Member) (p : Nat) : count (putMember ms m) p =
    (if m.pool = p ∧ m.active = true then 1 else 0) + count (eraseMember ms (memberKey m)) p :=
  count_cons _ _ _

theorem count_erase_other {ms : List Member} (hu : KeysUnique ms) (k : Nat × AccountId) {p : Nat}
    (h : k.1 ≠ p) : count (eraseMember ms k) p = count ms p := by
  have := count_erase hu k p
  cases hg : getMember ms k.1 k.2 with
  | none => rw [hg] at this; simpa using this
  | some m =>
    rw [hg] at this
    have hm : ¬ (m.pool = p ∧ m.active = true) := fun hc => h ((get_spec hg).2.1.symm.trans hc.1)
    simpa [hm] using this

/-- Replacing an active row of the pool by an active row keeps every count. -/
theorem count_replace {ms : List Member} (hu : KeysUnique ms) {m m' : Member} (p : Nat)
    (hg : getMember ms m'.pool m'.account = some m) (ha : m.active = m'.active) :
    count (putMember ms m') p = count ms p := by
  have h := count_erase hu (memberKey m') p
  change _ + (match getMember ms m'.pool m'.account with
    | some m => if m.pool = p ∧ m.active = true then 1 else 0 | none => 0) = _ at h
  rw [hg] at h
  rw [count_put, ← h, Nat.add_comm]
  simp only [(get_spec hg).2.1, ha]

end Iroha.Isi.Soracloud.Hf
