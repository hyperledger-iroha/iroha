import Iroha.Isi.Governance.CitizenReferenda
import Iroha.Isi.Governance.LockCatalog
import Iroha.Isi.Governance.SignedBallot
import Iroha.Isi.Governance.LockDuration

/-!
# One bond backs one open citizen referendum

Creation needs citizenship, release waits for the citizen's own referendum, and a rekey moves the
bond together with the authorship. So in every reachable state each citizen referendum that is not
closed has its own proposer, and that proposer holds a citizenship record. The same history keeps
every lock under its owner, so that no signed ballot stops a block (`SignedBallot`), and every lock
of a citizen referendum short, so that its place becomes free (`LockDuration`).

`rekeyed` is what `rekey_account_id` does to the tables of this family.
`Iroha.Isi.Account.Rekey` models the whole instruction.
-/

namespace Iroha.Isi.Governance.Public
variable {P : Type}

/-- The executing block finds the referendum not closed. A missing record counts as open. -/
def unclosed (s : State P) (r : RefId) : Bool := !(s.referenda r).any (·.closedAt s.height)

/-- Every citizen referendum that is not closed is its proposer's latest, and the proposer has a
citizenship record. -/
def Bonded (s : State P) : Prop :=
  ∀ r x, s.citizenRows r = some x → unclosed s r = true →
    s.proposers x.proposer = some r ∧ (s.citizens.get x.proposer).isSome = true

theorem previous_open {s : State P} {a : AccountId} {r : RefId} (hp : s.proposers a = some r)
    (ho : unclosed s r = true) : previousClosed s a = false := by
  simpa [previousClosed, hp, unclosed] using ho

def moved (old new a : AccountId) : AccountId := if a = old then new else a

/-- `replace_account_id_in_citizens`, `replace_account_id_in_citizen_referenda` and the locks of
`replace_account_id_in_governance`. -/
def rekeyed (old new : AccountId) (s : State P) : State P :=
  { s with
    locks := s.locks.map fun e =>
      ((e.1.1, moved old new e.1.2), { e.2 with owner := moved old new e.2.owner })
    citizens := match s.citizens.get old with
      | none => s.citizens
      | some c => (s.citizens.del old).set new c
    proposers := match s.proposers old with
      | none => s.proposers
      | some r => put (put s.proposers old none) new (some r)
    citizenRows := match s.proposers old with
      | none => s.citizenRows
      | some _ => fun r => (s.citizenRows r).map fun x =>
          { x with proposer := if x.proposer = old then new else x.proposer } }

/-- What one step may change of the tables that `Bonded` reads. -/
structure Quiet (s t : State P) : Prop where
  proposers : t.proposers = s.proposers
  rows : t.citizenRows = s.citizenRows
  citizens : ∀ a, (s.citizens.get a).isSome = true → (t.citizens.get a).isSome = true
  /-- Closing is final. -/
  closed : ∀ r, unclosed t r = true → unclosed s r = true

theorem Quiet.bonded {s t : State P} (q : Quiet s t) (h : Bonded s) : Bonded t := by
  intro r x hx ho
  obtain ⟨hp, hc⟩ := h r x (q.rows ▸ hx) (q.closed r ho)
  exact ⟨by rw [q.proposers]; exact hp, q.citizens _ hc⟩

theorem vote_quiet {K : Kernel P} {n : Names} {r : Right} {act : Action} {a : AccountId}
    {b : Ballot} {w w' : World (State P)} (h : (vote K n r act a b).run w = .ok ((), w')) :
    Quiet w.fam w'.fam := by
  obtain ⟨f₀, _, hf₀, _, _, _, hs, _⟩ := vote_window h
  obtain ⟨f, p, hf, _, _, pol, l, rfl⟩ := vote_policy h
  obtain rfl := Option.some.inj (hf₀.symm.trans hf)
  refine ⟨rfl, rfl, fun _ h => h, fun x hx => ?_⟩
  by_cases he : x = b.rid
  · subst he
    simp only [unclosed, voted, put_same, Option.any_some, Bool.not_eq_true'] at hx
    simp only [unclosed, hf, Option.any_some, Bool.not_eq_true']
    cases hst : f₀.status <;> cases hpl : f₀.plain <;>
      simp_all [Referendum.closedAt]
  · simpa only [unclosed, voted, put_ne _ _ he] using hx

theorem register_quiet {K : Kernel P} {a o : AccountId} {q : Nat} {w w' : World (State P)}
    (h : (RegisterCitizen.exec K a o q).run w = .ok ((), w')) : Quiet w.fam w'.fam := by
  obtain ⟨_, hb⟩ := (RegisterCitizen.ok_iff ..).1 h
  rcases hb with ⟨_, rfl⟩ | ⟨_, _, _, _, _, rfl⟩ <;>
    exact ⟨rfl, rfl, fun x hx => by
      simp only [RegisterCitizen.recorded, Table.get_set]; split <;> simp_all, fun _ h => h⟩

theorem create_bonded {n : Names} {a : AccountId} {d : CreateCitizenReferendum.Draft}
    {w w' : World (State P)} (hi : Bonded w.fam)
    (h : (CreateCitizenReferendum.exec n a d).run w = .ok ((), w')) : Bonded w'.fam := by
  have hc := (CreateCitizenReferendum.authority h).2.2.1
  have hq := CreateCitizenReferendum.holds h (g := (previousClosed w.fam a, .policy))
    (by simp [CreateCitizenReferendum.checks, CreateCitizenReferendum.mayCreate])
  obtain ⟨_, rfl⟩ := (CreateCitizenReferendum.ok_iff ..).1 h
  intro r x hx ho
  by_cases he : r = d.rid
  · subst he
    simp only [CreateCitizenReferendum.created, put_same, Option.some.injEq] at hx
    subst hx
    refine ⟨put_same .., ?_⟩
    simp only [isCitizen] at hc
    show (w.fam.citizens.get a).isSome = true
    cases hg : w.fam.citizens.get a with
    | none => simp [hg] at hc
    | some _ => rfl
  · simp only [CreateCitizenReferendum.created, put_ne _ _ he] at hx
    have ho' : unclosed w.fam r = true := by
      simpa only [unclosed, CreateCitizenReferendum.created, put_ne _ _ he] using ho
    obtain ⟨hp, hb⟩ := hi r x hx ho'
    have hn : x.proposer ≠ a := fun e => by
      rw [e] at hp
      rw [previous_open hp ho'] at hq
      cases hq
    exact ⟨(put_ne _ _ hn).trans hp, hb⟩

theorem unregister_bonded {K : Kernel P} {a o : AccountId} {w w' : World (State P)}
    (hi : Bonded w.fam) (h : (UnregisterCitizen.exec K a o).run w = .ok ((), w')) :
    Bonded w'.fam := by
  have hq := (UnregisterCitizen.releasable h).2.1
  obtain ⟨_, _, _, _, rfl⟩ := (UnregisterCitizen.ok_iff ..).1 h
  intro r x hx ho
  obtain ⟨hp, hb⟩ := hi r x hx ho
  have hn : x.proposer ≠ o := fun e => by
    rw [e] at hp
    rw [previous_open hp ho] at hq
    cases hq
  refine ⟨hp, ?_⟩
  simp only [UnregisterCitizen.removed, Table.get_del, hn, if_false]
  exact hb

/-- The rekey is refused while the new ID has an open referendum of its own. -/
theorem rekey_bonded {old new : AccountId} {s : State P} (hi : Bonded s)
    (clear : previousClosed s new = true) : Bonded (rekeyed old new s) := by
  have hnew : ∀ r x, s.citizenRows r = some x → unclosed s r = true → x.proposer ≠ new :=
    fun r x hx ho e => by
      have hp := (hi r x hx ho).1
      rw [e] at hp
      rw [previous_open hp ho] at clear
      cases clear
  have hcit : ∀ a, a ≠ old → (s.citizens.get a).isSome = true →
      ((rekeyed old new s).citizens.get a).isSome = true := by
    intro a ha hs
    simp only [rekeyed]
    cases s.citizens.get old with
    | none => exact hs
    | some c =>
      simp only [Table.get_set, Table.get_del, ha, if_false]
      split
      · rfl
      · exact hs
  intro r x hx ho
  have ho' : unclosed s r = true := ho
  cases ho₀ : s.proposers old with
  | none =>
    have hx' : s.citizenRows r = some x := by simpa only [rekeyed, ho₀] using hx
    obtain ⟨hp, hb⟩ := hi r x hx' ho'
    have hn : x.proposer ≠ old := fun e => by rw [e, ho₀] at hp; cases hp
    exact ⟨by simpa only [rekeyed, ho₀] using hp, hcit _ hn hb⟩
  | some q =>
    simp only [rekeyed, ho₀, Option.map_eq_some_iff] at hx
    obtain ⟨y, hy, rfl⟩ := hx
    obtain ⟨hp, hb⟩ := hi r y hy ho'
    by_cases he : y.proposer = old
    · rw [he] at hp hb
      simp only [he, if_true]
      refine ⟨by simp only [rekeyed, ho₀, put_same]; rw [← ho₀, hp], ?_⟩
      simp only [rekeyed]
      cases hc : s.citizens.get old with
      | none => rw [hc] at hb; cases hb
      | some c => simp only [Table.get_set, if_true]; rfl
    · have hn := hnew r y hy ho'
      simp only [he, if_false]
      exact ⟨by simp only [rekeyed, ho₀, put_ne _ _ hn, put_ne _ _ he]; exact hp, hcit _ he hb⟩

/-- What the policy and the window of a referendum are, whatever its status and result. -/
def Referendum.terms (f : Referendum) : Option Policy × Nat × Nat := (f.policy, f.hStart, f.hEnd)

/-- What every other step keeps: these tables, the terms of each referendum, and the addition. No
referendum reopens, no lock appears, and the height does not fall. -/
structure Elsewhere (s t : State P) : Prop extends Quiet s t where
  locks : ∀ x k, t.locks.get x = some k → s.locks.get x = some k
  terms : ∀ r, (t.referenda r).map Referendum.terms = (s.referenda r).map Referendum.terms
  selected : s.selected = true → t.selected = true
  height : s.height ≤ t.height

/-- Everything that writes a citizenship record, a lock, a proposer or a citizen referendum, the other
instructions of the family, and what ends a referendum. -/
inductive BondStep (K : Kernel P) (n : Names) : State P → State P → Prop
  | register : (RegisterCitizen.exec K a o q).run w = .ok ((), w') → BondStep K n w.fam w'.fam
  | unregister : (UnregisterCitizen.exec K a o).run w = .ok ((), w') → BondStep K n w.fam w'.fam
  | create : (CreateCitizenReferendum.exec n a d).run w = .ok ((), w') → BondStep K n w.fam w'.fam
  | vote : (routed K n act a b).run w = .ok ((), w') → BondStep K n w.fam w'.fam
  | slash : (Slash.apply K n r o q reason).run w = .ok ((), w') → BondStep K n w.fam w'.fam
  | restitute : (Restitute.apply K n r o q reason).run w = .ok ((), w') →
      BondStep K n w.fam w'.fam
  | unlock : (Unlock.apply K r o).run w = .ok ((), w') → BondStep K n w.fam w'.fam
  | rekey : previousClosed s new = true → BondStep K n s (rekeyed old new s)
  /-- Blocks, closures and other instructions. -/
  | other : Elsewhere s t → BondStep K n s t

theorem step_bonded {K : Kernel P} {n : Names} {s t : State P} (hi : Bonded s)
    (h : BondStep K n s t) : Bonded t := by
  cases h with
  | register h => exact (register_quiet h).bonded hi
  | unregister h => exact unregister_bonded hi h
  | create h => exact create_bonded hi h
  | vote h => exact (vote_quiet (routed_run .. ▸ h)).bonded hi
  | slash h =>
    obtain ⟨_, _, _, _, _, _, rfl⟩ := (Slash.apply_ok ..).1 h
    exact hi
  | restitute h =>
    obtain ⟨_, _, _, _, _, _, rfl⟩ := (Restitute.apply_ok ..).1 h
    exact hi
  | unlock h =>
    obtain ⟨_, _, _, ⟨_, rfl⟩ | ⟨_, _, _, _, rfl⟩⟩ := (Unlock.apply_ok ..).1 h <;> exact hi
  | rekey clear => exact rekey_bonded hi clear
  | other q => exact q.toQuiet.bonded hi

/-- A lock found after a rekey was found before it, under the ID that the rekey moved. -/
theorem get_moved {old new : AccountId} {t : Table (RefId × AccountId) Lock} {x : RefId × AccountId}
    {k : Lock} (h : Table.get (t.map fun e =>
      ((e.1.1, moved old new e.1.2), { e.2 with owner := moved old new e.2.owner })) x = some k) :
    ∃ a l, t.get (x.1, a) = some l ∧ moved old new a = x.2 ∧
      k = { l with owner := moved old new l.owner } := by
  induction t with
  | nil => cases h
  | cons e t ih =>
    obtain ⟨⟨r, a⟩, l⟩ := e
    simp only [List.map_cons, Table.get] at h
    split at h
    · rename_i he
      cases h
      exact ⟨a, l, by simp [Table.get, he], by rw [he], rfl⟩
    · rename_i he
      obtain ⟨b, l', hg, hb, hk⟩ := ih h
      refine ⟨b, l', ?_, hb, hk⟩
      have hn : ¬((x.1, b) = (r, a)) := fun e => he (by
        obtain ⟨h₁, h₂⟩ := Prod.mk.inj e
        exact Prod.ext h₁ (by rw [← hb, h₂]))
      simp only [Table.get, if_neg hn]
      exact hg

theorem step_owned {K : Kernel P} {n : Names} {s t : State P} (hi : Owned s)
    (h : BondStep K n s t) : Owned t := by
  cases h with
  | register h =>
    obtain ⟨_, hb⟩ := (RegisterCitizen.ok_iff ..).1 h
    rcases hb with ⟨_, rfl⟩ | ⟨_, _, _, _, _, rfl⟩ <;> exact hi
  | unregister h =>
    obtain ⟨_, _, _, _, rfl⟩ := (UnregisterCitizen.ok_iff ..).1 h
    exact hi
  | create h =>
    obtain ⟨_, rfl⟩ := (CreateCitizenReferendum.ok_iff ..).1 h
    exact hi
  | vote h => exact vote_owned hi (routed_run .. ▸ h)
  | slash h =>
    obtain ⟨k₀, hk₀, _, _, _, _, rfl⟩ := (Slash.apply_ok ..).1 h
    intro x a k hk
    simp only [Slash.slashed, Table.get_set] at hk
    split at hk
    · rename_i he
      cases hk
      have ho := hi _ _ _ hk₀
      rw [(Prod.mk.inj he).2]
      exact ho
    · exact hi x a k hk
  | restitute h =>
    obtain ⟨k₀, hk₀, _, _, _, _, rfl⟩ := (Restitute.apply_ok ..).1 h
    intro x a k hk
    simp only [Restitute.restored, Table.get_set] at hk
    split at hk
    · rename_i he
      cases hk
      have ho := hi _ _ _ hk₀
      rw [(Prod.mk.inj he).2]
      exact ho
    · exact hi x a k hk
  | unlock h =>
    obtain ⟨_, _, _, ⟨_, rfl⟩ | ⟨_, _, _, _, rfl⟩⟩ := (Unlock.apply_ok ..).1 h <;>
    · intro x a k hk
      simp only [Unlock.swept, Table.get_del] at hk
      split at hk
      · cases hk
      · exact hi x a k hk
  | rekey _ =>
    intro x a k hk
    obtain ⟨b, l, hg, hb, rfl⟩ := get_moved hk
    exact (congrArg (moved _ _) (hi x b l hg)).trans hb
  | other q => exact fun x a k h => hi x a k (q.locks _ _ h)

inductive BondReachable (K : Kernel P) (n : Names) (start : State P) : State P → Prop
  | start : BondReachable K n start start
  | step : BondReachable K n start s → BondStep K n s t → BondReachable K n start t

theorem reachable_bonded {K : Kernel P} {n : Names} {start s : State P} (hi : Bonded start)
    (h : BondReachable K n start s) : Bonded s := by
  induction h with
  | start => exact hi
  | step _ hs ih => exact step_bonded ih hs

/-! ## Every place becomes free -/

/-- The locks of a citizen referendum are bounded by its own terms: no lock lasts longer than its
limit `longestIn`, counted from now or from the last voting height, whichever is earlier. -/
structure Short (s : State P) : Prop where
  selected : ∀ r, (s.citizenRows r).isSome = true → s.selected = true
  locks : ∀ r f p a k, (s.citizenRows r).isSome = true → s.referenda r = some f →
    f.policy = some p → s.locks.get (r, a) = some k →
      k.duration ≤ longestIn f p ∧ k.expiry ≤ min s.height f.hEnd + longestIn f p

/-- Steps that write no ballot and create no referendum. -/
theorem Short.kept {s t : State P} (hi : Short s)
    (selected : s.selected = true → t.selected = true) (height : s.height ≤ t.height)
    (rows : ∀ r, (t.citizenRows r).isSome = true → (s.citizenRows r).isSome = true)
    (terms : ∀ r, (t.referenda r).map Referendum.terms = (s.referenda r).map Referendum.terms)
    (locks : ∀ r a k, t.locks.get (r, a) = some k → ∃ a' k', s.locks.get (r, a') = some k' ∧
      k.duration = k'.duration ∧ k.expiry = k'.expiry) : Short t := by
  refine ⟨fun r h => selected (hi.selected r (rows r h)), fun r f p a k hr hf hp hk => ?_⟩
  obtain ⟨a', k', hk', hd, he⟩ := locks r a k hk
  have ht := terms r
  rw [hf] at ht
  cases hg : s.referenda r with
  | none => rw [hg] at ht; cases ht
  | some g =>
    rw [hg] at ht
    simp only [Option.map_some, Option.some.injEq, Referendum.terms, Prod.mk.injEq] at ht
    obtain ⟨h₁, h₂, h₃⟩ := ht
    obtain ⟨h₄, h₅⟩ := hi.locks r g p a' k' (rows r hr) hg (h₁ ▸ hp) hk'
    have hl : longestIn f p = longestIn g p := by simp only [longestIn, longestLock, h₂, h₃]
    rw [hl, hd, he, h₃]
    exact ⟨h₄, by omega⟩

theorem vote_short {K : Kernel P} {n : Names} {act : Action} {a : AccountId} {b : Ballot}
    {w w' : World (State P)} (hi : Short w.fam)
    (h : (routed K n act a b).run w = .ok ((), w')) : Short w'.fam := by
  rw [routed_run] at h
  obtain ⟨k₁, hk₁, hd₁, he₁⟩ := vote_dated h
  obtain ⟨f, p, hf, hp, hk, pol, l, rfl⟩ := vote_policy h
  refine ⟨hi.selected, fun r f' p' x k (hr : (w.fam.citizenRows r).isSome = true) hf' hp' hl => ?_⟩
  by_cases he : r = b.rid
  · subst he
    simp only [voted, put_same, Option.some.injEq] at hf'
    subst hf'
    have hpol : f.policy = some p := by
      simp only [policyOf, hf, Option.bind_some, Referendum.plainPolicy] at hp
      split at hp
      · exact hp
      · cases hp
    obtain rfl : p = p' := Option.some.inj (hpol.symm.trans hp')
    show k.duration ≤ longestIn f p ∧ k.expiry ≤ min w.fam.height f.hEnd + longestIn f p
    by_cases hx : x = a
    · subst hx
      obtain rfl := Option.some.inj (hk₁.symm.trans hl)
      have hc : ballotRight w.fam b.rid = .citizenship := by
        rw [ballotRight, hi.selected _ hr, hr]; rfl
      have h₁ := hk (lockOk (ballotRight w.fam b.rid) p f w.fam x b, .policy)
        (by simp [policyChecks])
      have h₂ := of_decide_eq_true (hk (decide (f.hStart ≤ w.fam.height ∧ w.fam.height ≤ f.hEnd),
        .policy) (by simp [policyChecks]))
      rw [hc] at h₁
      simp only [lockOk, decide_eq_true_eq] at h₁
      have hd : b.duration ≤ longestIn f p := by
        cases hg : w.fam.locks.get (b.rid, x) with
        | none => rwa [hg] at h₁
        | some k₀ =>
          rwa [hg, longest_fixed (hi.locks b.rid f p x k₀ hr hf hpol hg).1] at h₁
      omega
    · have hn : ¬((b.rid, x) = (b.rid, a)) := fun e => hx (Prod.mk.inj e).2
      simp only [voted, Table.get_set, if_neg hn] at hl
      exact hi.locks b.rid f p x k hr hf hpol hl
  · have hn : ¬((r, x) = (b.rid, a)) := fun e => he (Prod.mk.inj e).1
    simp only [voted, put_ne _ _ he] at hf'
    simp only [voted, Table.get_set, if_neg hn] at hl
    exact hi.locks r f' p' x k hr hf' hp' hl

theorem create_short {n : Names} {a : AccountId} {d : CreateCitizenReferendum.Draft}
    {w w' : World (State P)} (hi : Short w.fam)
    (h : (CreateCitizenReferendum.exec n a d).run w = .ok ((), w')) : Short w'.fam := by
  have hsel := (CreateCitizenReferendum.authority h).1
  have hfree := (CreateCitizenReferendum.fresh h).2.2.2.1
  obtain ⟨_, rfl⟩ := (CreateCitizenReferendum.ok_iff ..).1 h
  refine ⟨fun _ _ => hsel, fun r f p x k hr hf hp hk => ?_⟩
  by_cases he : r = d.rid
  · subst he
    exact absurd ((hfree x).symm.trans hk) (by simp)
  · simp only [CreateCitizenReferendum.created, put_ne _ _ he] at hr hf
    exact hi.locks r f p x k hr hf hp hk

theorem step_short {K : Kernel P} {n : Names} {s t : State P} (hi : Short s)
    (h : BondStep K n s t) : Short t := by
  cases h with
  | register h =>
    obtain ⟨_, hb⟩ := (RegisterCitizen.ok_iff ..).1 h
    rcases hb with ⟨_, rfl⟩ | ⟨_, _, _, _, _, rfl⟩ <;>
      exact hi.kept id (Nat.le_refl _) (fun _ h => h) (fun _ => rfl) fun _ a k h => ⟨a, k, h, rfl, rfl⟩
  | unregister h =>
    obtain ⟨_, _, _, _, rfl⟩ := (UnregisterCitizen.ok_iff ..).1 h
    exact hi.kept id (Nat.le_refl _) (fun _ h => h) (fun _ => rfl) fun _ a k h => ⟨a, k, h, rfl, rfl⟩
  | create h => exact create_short hi h
  | vote h => exact vote_short hi h
  | slash h =>
    obtain ⟨k₀, hk₀, _, _, _, _, rfl⟩ := (Slash.apply_ok ..).1 h
    refine hi.kept id (Nat.le_refl _) (fun _ h => h) (fun _ => rfl) fun r a k hk => ?_
    simp only [Slash.slashed, Table.get_set] at hk
    split at hk
    · rename_i he
      cases hk
      exact ⟨a, k₀, he ▸ hk₀, rfl, rfl⟩
    · exact ⟨a, k, hk, rfl, rfl⟩
  | restitute h =>
    obtain ⟨k₀, hk₀, _, _, _, _, rfl⟩ := (Restitute.apply_ok ..).1 h
    refine hi.kept id (Nat.le_refl _) (fun _ h => h) (fun _ => rfl) fun r a k hk => ?_
    simp only [Restitute.restored, Table.get_set] at hk
    split at hk
    · rename_i he
      cases hk
      exact ⟨a, k₀, he ▸ hk₀, rfl, rfl⟩
    · exact ⟨a, k, hk, rfl, rfl⟩
  | unlock h =>
    obtain ⟨_, _, _, ⟨_, rfl⟩ | ⟨_, _, _, _, rfl⟩⟩ := (Unlock.apply_ok ..).1 h <;>
    · refine hi.kept id (Nat.le_refl _) (fun _ h => h) (fun _ => rfl) fun r a k hk => ?_
      simp only [Unlock.swept, Table.get_del] at hk
      split at hk
      · cases hk
      · exact ⟨a, k, hk, rfl, rfl⟩
  | @rekey _ new old _ =>
    refine hi.kept id (Nat.le_refl _) (fun r h => ?_) (fun _ => rfl) fun r a k hk => ?_
    · cases hq : s.proposers old with
      | none => simpa only [rekeyed, hq] using h
      | some _ => simpa only [rekeyed, hq, Option.isSome_map] using h
    · obtain ⟨b, l, hg, _, rfl⟩ := get_moved hk
      exact ⟨b, l, hg, rfl, rfl⟩
  | other q =>
    exact hi.kept q.selected q.height (fun r h => q.rows ▸ h) q.terms
      fun r a k h => ⟨a, k, q.locks _ _ h, rfl, rfl⟩

/-- A root on which the addition was just selected has no citizen referendum, so no lock in one. -/
theorem fresh_short {s : State P} (h : ∀ r, s.citizenRows r = none) : Short s :=
  ⟨fun r hr => (by rw [h r] at hr; cases hr), fun r _ _ _ _ hr => (by rw [h r] at hr; cases hr)⟩

theorem reachable_short {K : Kernel P} {n : Names} {start s : State P} (hi : Short start)
    (h : BondReachable K n start s) : Short s := by
  induction h with
  | start => exact hi
  | step _ hs ih => exact step_short ih hs

/-- Every lock of every referendum expires no later than its duration from now. -/
def Dated (s : State P) : Prop := ∀ x k, s.locks.get x = some k → k.dated s.height

theorem Dated.kept {s t : State P} (hi : Dated s) (height : s.height ≤ t.height)
    (locks : ∀ x k, t.locks.get x = some k → ∃ y k', s.locks.get y = some k' ∧
      k.duration = k'.duration ∧ k.expiry = k'.expiry) : Dated t := fun x k hk => by
  obtain ⟨y, k', hk', hd, he⟩ := locks x k hk
  have h : k'.expiry ≤ s.height + k'.duration := hi y k' hk'
  show k.expiry ≤ t.height + k.duration
  omega

theorem step_dated {K : Kernel P} {n : Names} {s t : State P} (hi : Dated s)
    (h : BondStep K n s t) : Dated t := by
  cases h with
  | register h =>
    obtain ⟨_, hb⟩ := (RegisterCitizen.ok_iff ..).1 h
    rcases hb with ⟨_, rfl⟩ | ⟨_, _, _, _, _, rfl⟩ <;> exact hi
  | unregister h =>
    obtain ⟨_, _, _, _, rfl⟩ := (UnregisterCitizen.ok_iff ..).1 h
    exact hi
  | create h =>
    obtain ⟨_, rfl⟩ := (CreateCitizenReferendum.ok_iff ..).1 h
    exact hi
  | vote h =>
    rw [routed_run] at h
    obtain ⟨k₁, hk₁, _, he₁⟩ := vote_dated h
    obtain ⟨f, p, _, _, _, pol, l, rfl⟩ := vote_policy h
    intro x k hk
    simp only [voted, Table.get_set] at hk hk₁
    split at hk
    · rw [if_pos trivial] at hk₁
      obtain rfl := Option.some.inj (hk₁.symm.trans hk)
      exact Nat.le_of_eq he₁
    · exact hi x k hk
  | slash h =>
    obtain ⟨k₀, hk₀, _, _, _, _, rfl⟩ := (Slash.apply_ok ..).1 h
    refine hi.kept (Nat.le_refl _) fun x k hk => ?_
    simp only [Slash.slashed, Table.get_set] at hk
    split at hk
    · cases hk; exact ⟨_, k₀, hk₀, rfl, rfl⟩
    · exact ⟨x, k, hk, rfl, rfl⟩
  | restitute h =>
    obtain ⟨k₀, hk₀, _, _, _, _, rfl⟩ := (Restitute.apply_ok ..).1 h
    refine hi.kept (Nat.le_refl _) fun x k hk => ?_
    simp only [Restitute.restored, Table.get_set] at hk
    split at hk
    · cases hk; exact ⟨_, k₀, hk₀, rfl, rfl⟩
    · exact ⟨x, k, hk, rfl, rfl⟩
  | unlock h =>
    obtain ⟨_, _, _, ⟨_, rfl⟩ | ⟨_, _, _, _, rfl⟩⟩ := (Unlock.apply_ok ..).1 h <;>
    · refine hi.kept (Nat.le_refl _) fun x k hk => ?_
      simp only [Unlock.swept, Table.get_del] at hk
      split at hk
      · cases hk
      · exact ⟨x, k, hk, rfl, rfl⟩
  | rekey _ =>
    refine hi.kept (Nat.le_refl _) fun x k hk => ?_
    obtain ⟨b, l, hg, _, rfl⟩ := get_moved hk
    exact ⟨_, l, hg, rfl, rfl⟩
  | other q => exact hi.kept q.height fun x k hk => ⟨x, k, q.locks _ _ hk, rfl, rfl⟩

theorem reachable_dated {K : Kernel P} {n : Names} {start s : State P} (hi : Dated start)
    (h : BondReachable K n start s) : Dated s := by
  induction h with
  | start => exact hi
  | step _ hs ih => exact step_dated ih hs

/-- A citizen referendum has one limit for everybody, from its window and its policy. In every
reachable state it applies to a first ballot and to a raise alike, and at no height of the window is
the reported minimum above it. So whoever may vote can choose a duration, and a client needs no
other value to know the limit. -/
theorem range_exists {K : Kernel P} {n : Names} {start s : State P} (hs : Short start)
    (hd : Dated start) (h : BondReachable K n start s) {r : RefId} {f : Referendum} {p : Policy}
    (hr : (s.citizenRows r).isSome = true) (hf : s.referenda r = some f)
    (hp : f.policy = some p) (hh : f.hStart ≤ s.height) (a : AccountId) :
    longestLock p f (s.locks.get (r, a)) = longestIn f p ∧
      shortestLock p f.hEnd s.height (s.locks.get (r, a)) ≤ longestIn f p := by
  have hl : longestLock p f (s.locks.get (r, a)) = longestIn f p := by
    cases hg : s.locks.get (r, a) with
    | none => rfl
    | some k => exact longest_fixed ((reachable_short hs h).locks r f p a k hr hf hp hg).1
  exact ⟨hl, hl ▸ shortest_allowed p hh fun k hk => reachable_dated hd h _ k hk⟩

/-- Every place that a citizen referendum takes becomes free. In every reachable state its locks
expire at most `longestIn` blocks after the last voting height, whatever anybody votes and however
often. -/
theorem places_become_free {K : Kernel P} {n : Names} {start s : State P} (hi : Short start)
    (h : BondReachable K n start s) {r : RefId} {f : Referendum} {p : Policy} {a : AccountId}
    {k : Lock} (hr : (s.citizenRows r).isSome = true) (hf : s.referenda r = some f)
    (hp : f.policy = some p) (hk : s.locks.get (r, a) = some k) :
    k.expiry ≤ f.hEnd + longestIn f p := by
  have := ((reachable_short hi h).locks r f p a k hr hf hp hk).2
  omega

theorem reachable_owned {K : Kernel P} {n : Names} {start s : State P} (hi : Owned start)
    (h : BondReachable K n start s) : Owned s := by
  induction h with
  | start => exact hi
  | step _ hs ih => exact step_owned ih hs

/-- In no reachable state does a signed transaction stop a block through its ballot, whatever kind
of ballot it is and whoever signs it. -/
theorem reachable_never_faults {K : Kernel P} {n : Names} {start s : State P} (hi : Owned start)
    (h : BondReachable K n start s) (a : AccountId) {e : Executable} {i : Option Direct}
    (hb : bound e = .ok i) : tail s a i ≠ .fault :=
  bound_never_faults (reachable_owned hi h) a hb

/-- One bond backs one open referendum: two citizen referenda that are not closed have different
proposers, and each proposer has a citizenship record. -/
theorem one_bond_one_referendum {K : Kernel P} {n : Names} {start s : State P}
    (hi : Bonded start) (h : BondReachable K n start s) {r₁ r₂ : RefId} {x₁ x₂ : CitizenRow}
    (h₁ : s.citizenRows r₁ = some x₁) (o₁ : unclosed s r₁ = true)
    (h₂ : s.citizenRows r₂ = some x₂) (o₂ : unclosed s r₂ = true) :
    (s.citizens.get x₁.proposer).isSome = true ∧ (x₁.proposer = x₂.proposer → r₁ = r₂) := by
  have hb := reachable_bonded hi h
  obtain ⟨p₁, c₁⟩ := hb r₁ x₁ h₁ o₁
  obtain ⟨p₂, _⟩ := hb r₂ x₂ h₂ o₂
  refine ⟨c₁, fun e => ?_⟩
  rw [e, p₂] at p₁
  exact (Option.some.inj p₁).symm

/-- A root on which the addition was just selected has no citizen referendum. -/
theorem fresh_bonded {s : State P} (h : ∀ r, s.citizenRows r = none) : Bonded s :=
  fun r x hx => by rw [h r] at hx; cases hx

end Iroha.Isi.Governance.Public
