import Sumeragi.Exclusion

/-!
# Finite witnesses for proposed §15 Q2 exclusion

A and B alone cannot form a quorum for any of their n distinct values. In the
silent case D never signs. A, B and C time out through n−1 and nobody issues
an exclusion. In the second execution D adds the missing signature for a
hidden view-zero PrepareQC. The first TC has no high. All subsequent TCs
use A, B and D with D reporting that old QC. C can check the TC without
signing it. An exact ABC statement at zero supplies the override for every
such high. ABC then prepare and commit a distinct block at view n.

The same history also satisfies the two-TC rule without a separate ballot.
The original view-zero TC supplies the witness. The calculation with
separate statements assumes issuance, delivery and durable installation. It
keeps the old high pinned and assumes no additional driver pins. It does not
model storage, retrieval, restart, bytes or any guarantee of eventual progress.
-/
namespace Sumeragi.ExclusionTrace

open Exclusion BodyRetention

def c : Committee := ⟨[0,1,2,3], by decide, by decide, (· == 3), by decide⟩
def abc : Quorum c := ⟨(· < 3), by decide⟩
def abd : Quorum c := ⟨(· != 2), by decide⟩
def value (v : Nat) : Value := ⟨v, 1000 + v⟩

theorem honest3 {p : Nat} (hp : p ∈ abc) : p < 3 := of_decide_eq_true hp.2

/-- Extension with one normal PrepareQC and CommitQC when resume is set. -/
def localEvent (p n : Nat) (resume : Bool) (t : Nat) : Event :=
  if t < 2*n then
    if t % 2 = 0 then
      if p < 2 then .prepare (t/2) (value (t/2)) else .idle
    else if p = 2 ∧ resume ∧ 0 < t/2 then .idle else .timeout (t/2) none
  else if resume then
    if t = 2*n then .prepare n (value n)
    else if t = 2*n+1 then .learn n (value n)
    else if t = 2*n+2 then .commit n (value n)
    else .idle
  else .idle

/-- The faulty key only produces the original Prepare and later high reports. -/
def H (n : Nat) (resume : Bool) : History c where
  events p t :=
    if p < 3 then localEvent p n resume t
    else if p = 3 ∧ resume ∧ t < n then
      if t = 0 then .prepare 0 (value 0) else .timeout t (some 0)
    else .idle

variable {n p v e t : Nat} {resume : Bool}

theorem atEven (lt : v < n) :
    localEvent p n resume (2*v) = if p < 2 then .prepare v (value v) else .idle := by
  simp [localEvent, show 2*v < 2*n by omega]

theorem atOdd (lt : v < n) :
    localEvent p n resume (2*v+1) =
      if p = 2 ∧ resume ∧ 0 < v then .idle else .timeout v none := by
  simp [localEvent, show 2*v+1 < 2*n by omega, show (2*v+1)/2 = v by omega]

open Signer

theorem startOfView (le : v ≤ n) :
    before (localEvent p n resume) (2*v) =
      ⟨none, if p < 2 then v else 0, if p = 2 ∧ resume then min v 1 else v⟩ := by
  induction v with
  | zero => simp [before]
  | succ v ih =>
    rw [Nat.mul_succ, before, before, ih (by omega), atEven le, atOdd le]
    by_cases small : p < 2 <;> by_cases abstains : p = 2 ∧ resume
    all_goals cases v <;> simp [small, abstains, update] <;> split <;> omega

theorem follows : Follows (localEvent p n resume) := by
  intro t
  by_cases early : t < 2*n
  · let v := t/2
    have lt : v < n := by unfold v; omega
    have steps : t = 2*v ∨ t = 2*v+1 := by unfold v; omega
    rcases steps with first | second
    · rw [first, startOfView (Nat.le_of_lt lt), atEven lt]
      repeat' split
      all_goals simp [Allowed] <;> omega
    · rw [second, before, startOfView (Nat.le_of_lt lt), atEven lt, atOdd lt]
      repeat' split
      all_goals simp [Allowed, update, rank] <;> omega
  cases resume with
  | false => simp [localEvent, early, Allowed]
  | true =>
    have first : localEvent p n true (2*n) = .prepare n (value n) := by simp [localEvent]
    have second : localEvent p n true (2*n+1) = .learn n (value n) := by
      simp [localEvent, show ¬ (2*n+1 < 2*n) by omega]
    have third : localEvent p n true (2*n+2) = .commit n (value n) := by
      simp [localEvent, show ¬ (2*n+2 < 2*n) by omega]
    by_cases a : t = 2*n
    · rw [a, first, startOfView (Nat.le_refl _)]
      repeat' split
      all_goals simp [Allowed] <;> omega
    by_cases b : t = 2*n+1
    · rw [b, second]; trivial
    by_cases d : t = 2*n+2
    · rw [d, third, before, before, startOfView (Nat.le_refl _), first, second]
      simp [Allowed, update, rank]
      split <;> omega
    simp [localEvent, early, a, b, d, Allowed]

theorem terminalPrepare : PrepareQC (H n true) n (value n) := by
  refine ⟨abc, ?_⟩
  intro p hp
  exact ⟨2*n, by simp [H, honest3 hp, localEvent]⟩

theorem terminalCommit : CommitQC (H n true) n (value n) := by
  refine ⟨abc, ?_⟩
  intro p hp
  exact ⟨2*n+2, by simp [H, honest3 hp, localEvent, show ¬(2*n+2 < 2*n) by omega]⟩

def votes (n : Nat) (issue : Bool) (p e : Nat) : Prop := issue ∧ p < 3 ∧ e < n

theorem supplied (lt : e < n) : Certificate c (votes n true) e :=
  ⟨abc, fun _ hp => ⟨rfl, honest3 hp, lt⟩⟩

theorem hidden (pos : 0 < n) : PrepareQC (H n true) 0 (value 0) := by
  refine ⟨abd, ?_⟩
  intro p hp
  obtain ⟨mem, sub⟩ := hp
  simp [abd] at sub
  simp [c] at mem
  refine ⟨0, ?_⟩
  rcases mem with rfl | rfl | rfl | rfl <;>
    simp_all [H,localEvent,show 0 < 2*n by omega]

/-- C signs every timeout in the silent execution and the first timeout otherwise. -/
def plain (lt : e < n) (eligible : ¬ (resume ∧ 0 < e)) : TimeoutCert (H n resume) e where
  signers := abc
  reported _ := none
  high := none
  signed p hp := ⟨2*e+1, by simp [H, honest3 hp, atOdd lt, eligible]⟩
  bounded _ _ := Nat.zero_le _
  upper _ _ := Nat.le_refl _
  attained := ⟨0, by change 0 ∈ c.members ∧ abc.bitmap 0; decide, rfl⟩
  checked _ _ high := by cases high

/-- A and B time out with no lock. D can force the hidden QC into the TC. -/
def nested (lt : e < n) (pos : 0 < e) : TimeoutCert (H n true) e where
  signers := abd
  reported p := if p = 3 then some 0 else none
  high := some (0,value 0)
  signed p hp := by
    obtain ⟨mem, sub⟩ := hp
    simp [abd] at sub
    simp [c] at mem
    rcases mem with rfl | rfl | rfl | rfl
    · exact ⟨2*e+1, by simp [H, atOdd lt]⟩
    · exact ⟨2*e+1, by simp [H, atOdd lt]⟩
    · contradiction
    · exact ⟨e, by simp [H, lt, Nat.ne_of_gt pos]⟩
  bounded _ _ := by split <;> simp [rank]
  upper _ _ := by split <;> decide
  attained := ⟨3, by change 3 ∈ c.members ∧ abd.bitmap 3; decide, rfl⟩
  checked _ _ high := by cases high; exact hidden (by omega)

theorem evidence (lt : e < n) :
    ∃ tc : TimeoutCert (H n resume) e, ∀ u a, tc.high = some (u,a) →
      ∃ z, u ≤ z ∧ z < e ∧ Certificate c (votes n resume) z := by
  by_cases useHigh : resume ∧ 0 < e
  · obtain ⟨rfl, pos⟩ := useHigh
    refine ⟨nested lt pos, ?_⟩
    intro u a high
    cases high
    exact ⟨0, Nat.le_refl _, pos, supplied (by omega)⟩
  · exact ⟨plain lt useHigh, fun _ _ h => by cases h⟩

theorem valid : Rules (H n resume) (votes n resume) where
  signing p honest := by
    by_cases m : p < 3
    · simpa [H, m] using (follows (p:=p) (n:=n) (resume:=resume))
    have d : p ≠ 3 := by simpa [Committee.Honest, c] using honest
    intro t
    simp [H, m, d, Allowed]
  learned p honest t u x learn := by
    have d : p ≠ 3 := by simpa [Committee.Honest, c] using honest
    simp [H, d, localEvent] at learn
    repeat' split at learn
    all_goals simp_all
    rw [← learn.2, learn.1]
    exact terminalPrepare
  issue _ _ _ ballot := evidence ballot.2.2
  justified p honest t e x prep := by
    have d : p ≠ 3 := by simpa [Committee.Honest, c] using honest
    have lt : e < n := by
      simp [H, d, localEvent] at prep
      repeat' split at prep
      all_goals simp at prep <;> omega
    obtain ⟨tc, earlier⟩ := evidence (resume:=resume) lt
    refine ⟨tc, ?_⟩
    intro u b high
    obtain ⟨z, h, strict, cert⟩ := earlier u b high
    exact Or.inr ⟨z, h, Nat.le_of_lt strict, cert⟩

theorem tooFew (x : Value) : ¬PrepareQC (H n false) v x := by
  rintro ⟨q, signed⟩
  have noC : q.bitmap 2 = false := by
    apply Bool.eq_false_iff.mpr
    intro hp
    obtain ⟨i, prep⟩ := signed 2 ⟨by decide, hp⟩
    simp [H,localEvent] at prep
    repeat' split at prep
    all_goals simp at prep <;> omega
  have noD : q.bitmap 3 = false := by
    apply Bool.eq_false_iff.mpr
    intro hp
    obtain ⟨i, prep⟩ := signed 3 ⟨by decide, hp⟩
    simp [H] at prep
  have size := q.exactSize
  cases ha : q.bitmap 0 <;> cases hb : q.bitmap 1 <;>
    simp [Committee.q, Committee.f, c, noC, noD, ha, hb] at size

/-- With C absent from positive-view timeouts, every such TC has a high.
The earlier override cannot be replaced by picking an empty-high TC. -/
theorem highRequired (pos : 0 < e) (tc : TimeoutCert (H n true) e) :
    tc.high ≠ none := by
  have noC : tc.signers.bitmap 2 = false := by
    apply Bool.eq_false_iff.mpr
    intro hp
    obtain ⟨i, h⟩ := tc.signed 2 ⟨by decide, hp⟩
    simp [H,localEvent] at h
    repeat' split at h
    all_goals simp at h <;> omega
  have member : 3 ∈ tc.signers := by
    refine ⟨by decide, ?_⟩
    have size := tc.signers.exactSize
    cases ha : tc.signers.bitmap 0 <;> cases hb : tc.signers.bitmap 1 <;>
      cases hd : tc.signers.bitmap 3 <;>
        simp [Committee.q, Committee.f, c, noC, ha, hb, hd] at size ⊢
  obtain ⟨i, h⟩ := tc.signed 3 member
  have upper := tc.upper 3 member
  intro none
  simp [H] at h
  repeat' split at h
  all_goals simp at h
  simp [none, ← h.2, rank] at upper

/-- For every positive-view high in this history the signed view-zero TC
with empty high is itself a sufficient witness. No new signatures are used. -/
theorem timeoutRules : HonestRules (H n true) where
  signing := (valid (n := n) (resume := true)).signing
  learned := (valid (n := n) (resume := true)).learned
  justified p honest t e x prep := by
    have d : p ≠ 3 := by simpa [Committee.Honest, c] using honest
    have lt : e < n := by
      simp [H, d, localEvent] at prep
      repeat' split at prep
      all_goals simp at prep <;> omega
    let first := plain (n := n) (e := 0) (resume := true) (by omega) (by simp)
    by_cases pos : 0 < e
    · refine ⟨nested lt pos, fun u a high => ?_⟩
      cases high
      exact Or.inr ⟨⟨0, first⟩, Nat.zero_le _, Nat.le_refl _, by simp [TimeoutExclusion.Evidence.block, first, plain]⟩
    · exact ⟨plain lt (by simp [pos]), fun _ _ h => by cases h⟩

/-- Restrict positive-view proposals to following the TC high unconditionally. -/
def AlwaysFollows (h : History c) : Prop :=
  ∀ p, c.Honest p → ∀ t e x, h.events p t = .prepare (e+1) x →
    ∃ tc : TimeoutCert h e, ∀ u a, tc.high = some (u, a) → x = a

/-- This override changes the proposal actually signed. Without a witness
the value would have to match the TC high, whose view is at most one. -/
theorem needsOverride (enough : 2 ≤ n) : ¬ AlwaysFollows (H n true) := by
  intro original
  have prep : (H n true).events 0 4 = .prepare 2 (value 2) := by
    by_cases two : n = 2
    · subst n; rfl
    · exact (atEven (p:=0) (resume:=true) (show 2 < n by omega))
  obtain ⟨tc, same⟩ := original 0 rfl 4 1 _ prep
  have present := highRequired (by decide) tc
  obtain ⟨p, hp, eq⟩ := tc.attained
  have bound := Nat.le_trans (Nat.le_of_eq eq) (tc.bounded p hp)
  cases h : tc.high with
  | none => exact present h
  | some pair =>
    obtain ⟨u, x⟩ := pair
    simp [h, rank] at bound
    obtain ⟨q, honest, i, voted⟩ := (tc.checked u x h).honestVote
    have honestKey : q ≠ 3 := by simpa [Committee.Honest, c] using honest
    rw [← same u x h] at voted
    simp [H,honestKey,localEvent] at voted
    repeat' split at voted
    all_goals simp [value] at voted <;> omega

/-- Pin value zero throughout, even before D supplies the old high. The
other reservations each have a known inclusive signing ceiling. -/
def record : Decision :=
  ⟨none, none, (· == 0), fun b => some b⟩

def remaining (n : Nat) (cut : Option Nat) : List Nat :=
  (List.range n).filter (fun b => !canDrop cut record b)

theorem pinnedPrefix (e : Nat) : remaining (e+1) (some e) = [0] := by
  have shape : List.range (e+1) = 0 :: List.range' 1 e := by
    rw [List.range_eq_range']; rfl
  unfold remaining
  rw [shape, List.filter_cons]
  have tail : (List.range' 1 e).filter (fun b => !canDrop (some e) record b) = [] := by
    apply clearPrefix
    · intro b hb
      have positive : b ≠ 0 := by have := List.mem_range'.mp hb; omega
      simp [names,record,positive]
    · intro b hb s hs
      have := List.mem_range'.mp hb
      simp [record] at hs
      omega
  rw [tail]
  rfl

/-- At least two pressure views force a real override at view 2. Every
prefix leaves at most the one pinned block in this release calculation. -/
theorem productive (enough : 2 ≤ n) :
    Rules (H n true) (votes n true) ∧ HonestRules (H n true) ∧ ¬ AlwaysFollows (H n true) ∧
    PrepareQC (H n true) 0 (value 0) ∧
    (∀ e < n, Certificate c (votes n true) e ∧ remaining (e+1) (some e) = [0]) ∧
    (∃ tc : TimeoutCert (H n true) 1, tc.high = some (0,value 0) ∧
      Certificate c (votes n true) 0 ∧ value 2 ≠ value 0) ∧
    CommitQC (H n true) n (value n) := by
  have pos : 0 < n := by omega
  exact ⟨valid, timeoutRules, needsOverride enough, hidden pos, fun e lt => ⟨supplied lt, pinnedPrefix e⟩,
    ⟨nested enough (by decide), rfl, supplied pos, by decide⟩, terminalCommit⟩

/-- No issuer is required by the safety predicates. The silent execution
has a TC at every attempted view and every body stays held. -/
theorem withoutFormation (n : Nat) :
    Rules (H n false) (votes n false) ∧
    (∀ e < n, Nonempty (TimeoutCert (H n false) e) ∧
      (∀ x, ¬ PrepareQC (H n false) e x) ∧ ¬ Covered c (votes n false) e) ∧
    remaining n none = List.range n := by
  refine ⟨valid, ?_, ?_⟩
  · intro e lt
    refine ⟨⟨plain lt (by simp)⟩, tooFew, ?_⟩
    rintro ⟨_, _, q, signed⟩
    obtain ⟨p, hp, _⟩ := q.honestSigner
    exact Bool.false_ne_true (signed p hp).1
  · simp [remaining, canDrop, releasable, names, record, lockAbove]

end Sumeragi.ExclusionTrace
