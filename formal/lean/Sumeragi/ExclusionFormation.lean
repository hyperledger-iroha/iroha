import Sumeragi.ExclusionTrace

/-!
# Formation of proposed §15 Q2 evidence at one signing context

For a fixed history of original protocol signatures, test whether adding
specific willing issuers at one view preserves the proposed rules and
completes an exact quorum. The timeout and issuance quorums may differ.
Only the maximum reported view needs its PrepareQC attachment. Every
earlier statement must already exist before adding any ballots here.

This is a signature projection. It does not schedule delivery, guarantee
willingness, authorize new messages or model persistence or retrieval.
-/

namespace Sumeragi.ExclusionFormation

open Exclusion

variable {C : Committee} {H : History C} {votes : Nat → Nat → Prop} {e z : Nat}

/-- An exact set of original timeout signatures with their optional lock views. -/
structure Reports (H : History C) (e : Nat) where
  signers : Quorum C
  reported : Nat → Option Nat
  signed : ∀ p ∈ signers, ∃ t, H.events p t = .timeout e (reported p)
  bounded : ∀ p ∈ signers, Signer.rank (reported p) ≤ e+1

namespace Reports

variable (r : Reports H e)

private def members := C.members.filter r.signers.bitmap

private theorem nonempty : r.members ≠ [] := by
  obtain ⟨p, hp, _⟩ := r.signers.honestSigner
  exact List.ne_nil_of_mem (List.mem_filter.mpr hp)

/-- Choose an actual signer at the maximum optional view. -/
def top := r.members.maxOn (fun p => Signer.rank (r.reported p)) r.nonempty

theorem member : r.top ∈ r.signers :=
  List.mem_filter.mp (show r.top ∈ r.members from List.maxOn_mem)

theorem upper (p : Nat) (hp : p ∈ r.signers) :
    Signer.rank (r.reported p) ≤ Signer.rank (r.reported r.top) :=
  List.le_apply_maxOn_of_mem (f := fun i => Signer.rank (r.reported i))
    (show p ∈ r.members from List.mem_filter.mpr hp)

/-- A nonempty high requires its signed PrepareQC and a covering old statement. -/
def supported (votes : Nat → Nat → Prop) : Prop :=
  ∀ u, r.reported r.top = some u →
    (∃ a, PrepareQC H u a) ∧ ∃ z, u ≤ z ∧ z < e ∧ Certificate C votes z

theorem assemble (ok : r.supported votes) :
    ∃ tc : TimeoutCert H e, ∀ u a, tc.high = some (u, a) →
      ∃ z, u ≤ z ∧ z < e ∧ Certificate C votes z := by
  have payload : ∃ high : Option (Nat × Value), high.map Prod.fst = r.reported r.top ∧
      ∀ u a, high = some (u, a) → PrepareQC H u a := by
    cases h : r.reported r.top with
    | none => exact ⟨none, rfl, fun _ _ bad => by cases bad⟩
    | some u =>
      obtain ⟨a, qc⟩ := (ok u h).1
      exact ⟨some (u, a), rfl, fun _ _ eq => by cases eq; exact qc⟩
  obtain ⟨high, view, checked⟩ := payload
  refine ⟨⟨r.signers, r.reported, high, r.signed, r.bounded, ?_, ?_, checked⟩, ?_⟩
  · intro p hp; rw [view]; exact r.upper p hp
  · exact ⟨r.top, r.member, by rw [view]⟩
  · intro u a h
    change high = some (u, a) at h
    exact (ok u (by rw [← view, h]; rfl)).2

end Reports

/-- No new ballot changes any older view, including earlier signer sets. -/
def add (C : Committee) (votes : Nat → Nat → Prop) (send : Nat → Prop) (e : Nat)
    (p z : Nat) : Prop :=
  votes p z ∨ z = e ∧ p ∈ C.members ∧ send p

variable {send : Nat → Prop}

private theorem retained (old : Certificate C votes z) :
    Certificate C (add C votes send e) z := by
  obtain ⟨q, signed⟩ := old
  exact ⟨q, fun p hp => Or.inl (signed p hp)⟩

private theorem prior (lt : z < e) (cert : Certificate C (add C votes send e) z) :
    Certificate C votes z := by
  obtain ⟨q, signed⟩ := cert
  refine ⟨q, ?_⟩
  intro p hp
  exact (signed p hp).resolve_right (fun h => Nat.ne_of_lt lt h.1)

/-- Adding even a proper subset of the willing signers may be permitted. -/
theorem extend (old : Rules H votes) (r : Reports H e) (ok : r.supported votes) :
    Rules H (add C votes send e) where
  signing := old.signing
  learned := old.learned
  issue p honest v ballot := by
    have witness : ∃ tc : TimeoutCert H v, ∀ u a, tc.high = some (u, a) →
        ∃ z, u ≤ z ∧ z < v ∧ Certificate C votes z := by
      rcases ballot with signed | ⟨rfl, _, _⟩
      · exact old.issue p honest v signed
      · exact r.assemble ok
    obtain ⟨tc, earlier⟩ := witness
    refine ⟨tc, ?_⟩
    intro u a h
    obtain ⟨z, covers, lt, cert⟩ := earlier u a h
    exact ⟨z, covers, lt, retained cert⟩
  justified p honest t v x prep := by
    obtain ⟨tc, authorized⟩ := old.justified p honest t v x prep
    refine ⟨tc, ?_⟩
    intro u a h
    rcases authorized u a h with same | ⟨z, covers, le, cert⟩
    · exact Or.inl same
    · exact Or.inr ⟨z, covers, le, retained cert⟩

/-- Necessary and sufficient conditions for a legal one-view extension.
Use any valid report set and any matching exact issuance quorum. -/
theorem formation (old : Rules H votes) :
    Rules H (add C votes send e) ∧ Certificate C (add C votes send e) e ↔
      (∃ r : Reports H e, r.supported votes) ∧
      ∃ q : Quorum C, ∀ p ∈ q, votes p e ∨ send p := by
  constructor
  · rintro ⟨legal, q, signed⟩
    obtain ⟨p, hp, honest⟩ := q.honestSigner
    obtain ⟨tc, earlier⟩ := legal.issue p honest e (signed p hp)
    let r : Reports H e := ⟨tc.signers, tc.reported, tc.signed, tc.bounded⟩
    refine ⟨⟨r, ?_⟩, q, ?_⟩
    · intro u reported
      obtain ⟨m, hm, attains⟩ := tc.attained
      have lower := tc.upper r.top r.member
      have upper := Nat.le_trans (Nat.le_of_eq attains) (r.upper m hm)
      have eq := Nat.le_antisymm lower upper
      change Signer.rank (r.reported r.top) = _ at eq
      rw [reported] at eq
      cases high : tc.high with
      | none => simp [high, Signer.rank] at eq
      | some pair =>
        obtain ⟨w, a⟩ := pair
        simp [high, Signer.rank] at eq
        subst w
        obtain ⟨z, covers, lt, cert⟩ := earlier u a high
        exact ⟨⟨a, tc.checked u a high⟩, z, covers, lt, prior lt cert⟩
    · intro i hi
      exact (signed i hi).imp_right fun h => h.2.2
  · rintro ⟨⟨r, ok⟩, q, signed⟩
    refine ⟨extend old r ok, q, ?_⟩
    intro p hp
    exact (signed p hp).imp_right fun h => ⟨rfl, hp.1, h⟩

/-- The signers need not become available simultaneously. For an exact
quorum, if every required ballot for this view remains available from
its own finite step onward, the last such step suffices. -/
theorem afterLast (old : Rules H votes) (r : Reports H e) (ok : r.supported votes)
    (q : Quorum C) (step : Nat → Nat) (available : Nat → Nat → Prop)
    (keep : ∀ p ∈ q, ∀ t, step p ≤ t → votes p e ∨ available t p) :
    ∃ p ∈ q, ∀ t, step p ≤ t →
      Rules H (add C votes (available t) e) ∧ Certificate C (add C votes (available t) e) e := by
  obtain ⟨i, hi, _⟩ := q.honestSigner
  let members := C.members.filter q.bitmap
  have present : i ∈ members := List.mem_filter.mpr hi
  let p := members.maxOn step (List.ne_nil_of_mem present)
  refine ⟨p, List.mem_filter.mp (show p ∈ members from List.maxOn_mem), ?_⟩
  intro t late
  refine (formation old).mpr ⟨⟨r, ok⟩, q, ?_⟩
  intro j hj
  have le : step j ≤ step p :=
    List.le_apply_maxOn_of_mem (f := step) (show j ∈ members from List.mem_filter.mpr hj)
  exact keep j hj t (Nat.le_trans le late)

/-- Every covered cut k needs a TC at or above k with no high at or above k.
In particular a system with only nonempty highs cannot bootstrap issuance. -/
theorem needsLowerHigh (rules : Rules H votes) {k : Nat} (covered : Covered C votes k) :
    ∃ e, k ≤ e ∧ Certificate C votes e ∧
      ∃ tc : TimeoutCert H e, Signer.rank (tc.high.map Prod.fst) ≤ k := by
  obtain ⟨e, bound, cert⟩ := covered
  induction e using Nat.strongRecOn with
  | ind e ih =>
    obtain ⟨q, signed⟩ := cert
    obtain ⟨p, hp, honest⟩ := q.honestSigner
    obtain ⟨tc, earlier⟩ := rules.issue p honest e (signed p hp)
    by_cases low : Signer.rank (tc.high.map Prod.fst) ≤ k
    · exact ⟨e, bound, ⟨q, signed⟩, tc, low⟩
    cases high : tc.high with
    | none => simp [high, Signer.rank] at low
    | some pair =>
      obtain ⟨u, a⟩ := pair
      simp [high, Signer.rank] at low
      obtain ⟨z, covers, lt, before⟩ := earlier u a high
      exact ih z lt (by omega) before

open ExclusionTrace in
/-- Exercise a genuine mixed report set. The nested TC contains two
empty reports and D's view-zero high. No later cut can replace cut zero. -/
theorem nestedRequirement :
    let tc := nested (n:=2) (e:=1) (by decide) (by decide)
    let r : Reports (ExclusionTrace.H 2 true) 1 :=
      ⟨tc.signers, tc.reported, tc.signed, tc.bounded⟩
    r.supported votes ↔ Certificate c votes 0 := by
  intro tc r
  have top : r.reported r.top = some 0 := by rfl
  constructor
  · intro ok
    obtain ⟨z, _, lt, cert⟩ := (ok 0 top).2
    rwa [show z = 0 by omega] at cert
  · intro cert u high
    rw [top] at high
    cases high
    exact ⟨⟨value 0, hidden (by decide)⟩, 0, Nat.le_refl _, by decide, cert⟩

/-! ## Split histories with one silent member

A and B prepare distinct, alternating views. A, B and C time out every
view without a lock. D stays silent. The last two issuance rounds have
signers AB and BC respectively. Mixing them would give a false quorum.
The same history supports one additional matching ballot by A.
-/
namespace Split

open BodyRetention Signer
open ExclusionTrace (c abc value honest3)

variable {n k v p t : Nat}

/-- Two local slots per attempted view, then idle. -/
def trace (n : Nat) : History c where
  events p t :=
    if p < 3 ∧ t < 2*n then
      if t % 2 = 0 then
        if p = (t/2) % 2 then .prepare (t/2) (value (t/2)) else .idle
      else .timeout (t/2) none
    else .idle

theorem even (hp : p < 3) (lt : v < n) :
    (trace n).events p (2*v) = if p = v%2 then .prepare v (value v) else .idle := by
  simp [trace, hp, show 2*v < 2*n by omega]

theorem odd (hp : p < 3) (lt : v < n) :
    (trace n).events p (2*v+1) = .timeout v none := by
  simp [trace, hp, show 2*v+1 < 2*n by omega, show (2*v+1)/2 = v by omega]

theorem floors (hp : p < 3) (le : v ≤ n) :
    let s := before ((trace n).events p) (2*v)
    s.lock = none ∧ s.voteFloor = v ∧ s.prepareFloor ≤ v := by
  induction v with
  | zero => simp [before]
  | succ v ih =>
    obtain ⟨lock, vote, prep⟩ := ih (by omega)
    rw [Nat.mul_succ]
    simp only [before, even hp le, odd hp le]
    split <;> simp [update, lock, vote] <;> omega

theorem obeys : Follows ((trace n).events p) := by
  intro t
  by_cases early : p < 3 ∧ t < 2*n
  · let v := t/2
    have lt : v < n := by unfold v; omega
    obtain ⟨lock, vote, prep⟩ := floors early.1 (Nat.le_of_lt lt)
    have times : t = 2*v ∨ t = 2*v+1 := by unfold v; omega
    rcases times with first | second
    · rw [first, even early.1 lt]
      split <;> simp [Allowed, prep, vote]
    · rw [second, before, even early.1 lt, odd early.1 lt]
      split <;> simp [Allowed, update, lock, vote, rank]
  · simp [trace, early, Allowed]

def reports (lt : e < n) : Reports (trace n) e where
  signers := abc
  reported _ := none
  signed _ hp := ⟨2*e+1, odd (honest3 hp) lt⟩
  bounded _ _ := Nat.zero_le _

theorem ready (lt : e < n) : (reports lt).supported votes := by
  intro _ h
  cases h

def empty : Nat → Nat → Prop := fun _ _ => False

theorem initial : Rules (trace n) empty where
  signing _ _ := obeys
  learned _ _ _ _ _ learn := by
    simp [trace] at learn
    repeat' split at learn
    all_goals contradiction
  issue _ _ _ ballot := ballot.elim
  justified p _ t e x prep := by
    have lt : e < n := by
      simp [trace] at prep
      repeat' split at prep
      all_goals simp at prep <;> omega
    obtain ⟨tc, checked⟩ := (reports lt).assemble (ready (votes:=empty) lt)
    refine ⟨tc, ?_⟩
    intro u a high
    obtain ⟨z, cover, strict, cert⟩ := checked u a high
    exact Or.inr ⟨z, cover, Nat.le_of_lt strict, cert⟩

private theorem endpoints (q : Quorum c) (silent : q.bitmap 3 = false) :
    0 ∈ q ∧ 2 ∈ q := by
  refine ⟨⟨by decide, ?_⟩, ⟨by decide, ?_⟩⟩
  all_goals
    have size := q.exactSize
    cases ha : q.bitmap 0 <;> cases hb : q.bitmap 1 <;> cases hc : q.bitmap 2 <;>
      simp [Committee.q, Committee.f, c, silent, ha, hb, hc] at size ⊢

theorem noReplay (x : Value) : ¬ PrepareQC (trace n) v x := by
  rintro ⟨q, signed⟩
  have silent : q.bitmap 3 = false := by
    apply Bool.eq_false_iff.mpr
    intro hp
    obtain ⟨_, h⟩ := signed 3 ⟨by decide, hp⟩
    simp [trace] at h
  obtain ⟨_, h⟩ := signed 2 (endpoints q silent).2
  simp [trace] at h
  repeat' split at h
  all_goals simp at h <;> omega

/-- AB issue at 2k and BC issue at 2k+1. Every honest key participated. -/
def divided (k : Nat) :=
  add c (add c empty (fun p => p = 0 ∨ p = 1) (2*k))
    (fun p => p = 1 ∨ p = 2) (2*k+1)

theorem splitLegal : Rules (trace (2*k+2)) (divided k) := by
  apply extend _ (reports (by omega)) (ready _)
  exact extend initial (reports (by omega)) (ready _)

theorem participates (hp : p ∈ abc) : ∃ e, divided k p e := by
  obtain ⟨mem, bm⟩ := hp
  simp [c] at mem
  simp [abc] at bm
  rcases mem with rfl | rfl | rfl | rfl
  · exact ⟨2*k, Or.inl (Or.inr ⟨rfl, by decide, Or.inl rfl⟩)⟩
  · exact ⟨2*k+1, Or.inr ⟨rfl, by decide, Or.inl rfl⟩⟩
  · exact ⟨2*k+1, Or.inr ⟨rfl, by decide, Or.inr rfl⟩⟩
  · contradiction

theorem noCut : ¬ Covered c (divided k) e := by
  rintro ⟨_, _, q, signed⟩
  have silent : q.bitmap 3 = false := by
    apply Bool.eq_false_iff.mpr
    intro hp
    have h := signed 3 ⟨by decide, hp⟩
    simp [divided, add, empty] at h
  obtain ⟨a, c'⟩ := endpoints q silent
  have first := signed 0 a
  have last := signed 2 c'
  simp [divided, add, empty] at first last
  omega

def joined (k : Nat) := add c (divided k) (· = 0) (2*k+1)

theorem oneMore :
    Rules (trace (2*k+2)) (joined k) ∧ Certificate c (joined k) (2*k+1) := by
  apply (formation splitLegal).mpr
  refine ⟨⟨reports (by omega), ready _⟩, abc, ?_⟩
  intro p hp
  have bound := honest3 hp
  by_cases a : p = 0
  · exact Or.inr a
  · exact Or.inl (Or.inr ⟨rfl, hp.1, by omega⟩)

/-- Each actor holds its own distinct signed bodies at the same height. -/
def held (k p : Nat) := (List.range (k+1)).map (fun i => 2*i+p)

theorem distinct : (held k p).Nodup := by
  unfold held List.Nodup
  rw [List.pairwise_map]
  exact List.Pairwise.imp (fun {_ _} lt => by omega) List.pairwise_lt_range

theorem disjoint {b : Nat} (a : b ∈ held k 0) (other : b ∈ held k 1) : False := by
  obtain ⟨_, _, first⟩ := List.mem_map.mp a
  obtain ⟨_, _, second⟩ := List.mem_map.mp other
  omega

/-- The reservation view equals the hash in this witness. No other pins. -/
def state (k p : Nat) : Decision :=
  ⟨none, none, fun _ => false, fun b => if b%2 = p ∧ b < 2*k+2 then some b else none⟩

theorem signed (small : p < 2) {b : Nat} (mem : b ∈ held k p) :
    (trace (2*k+2)).events p (2*b) = .prepare b (value b) ∧
    Tracked (state k p) b (value b) ∧ b ≤ 2*k+1 := by
  obtain ⟨i, hi, rfl⟩ := List.mem_map.mp mem
  have bound := List.mem_range.mp hi
  have lt : 2*i+p < 2*k+2 := by omega
  have parity : (2*i+p)%2 = p := by omega
  refine ⟨?_, ⟨2*i+p, ?_, Nat.le_refl _⟩, by omega⟩
  · simp [even (p:=p) (by omega) lt, parity]
  · simp [state, value, parity, lt]

/-- Both holders have k+1 signed bodies. Without matching ballots all
remain. With the one additional matching ballot a durable installation
would free the unpinned prefix under the proposed release predicate. -/
theorem pressure (k : Nat) (small : p < 2) :
    Rules (trace (2*k+2)) (divided k) ∧ ¬ Covered c (divided k) 0 ∧
    (held k p).Nodup ∧ (held k p).length = k+1 ∧
    (held k p).filter (fun b => !canDrop none (state k p) b) = held k p ∧
    Rules (trace (2*k+2)) (joined k) ∧ Certificate c (joined k) (2*k+1) ∧
    (held k p).filter (fun b => !canDrop (some (2*k+1)) (state k p) b) = [] := by
  refine ⟨splitLegal, noCut, distinct, by simp [held], ?_, oneMore.1, oneMore.2, ?_⟩
  · apply List.filter_eq_self.mpr
    intro b mem
    obtain ⟨s, hs, _⟩ := (signed small mem).2.1
    change (state k p).signed b = some s at hs
    simp [canDrop, releasable, hs]
    exact Or.inr rfl
  · apply clearPrefix
    · exact fun _ _ => ⟨rfl, rfl, rfl⟩
    · intro b mem s hs
      have bound := (signed small mem).2.2
      simp [state] at hs
      rwa [← hs.2]

end Split

/-! ## Choosing a quorum without relying on any faulty issuer -/

private theorem selected {chosen members : List Nat} (sub : chosen.Sublist members)
    (unique : members.Nodup) : members.filter chosen.contains = chosen := by
  induction sub with
  | slnil => rfl
  | @cons xs ys p sub ih =>
    obtain ⟨fresh, rest⟩ := List.nodup_cons.mp unique
    have absent : p ∉ xs := fun inList => fresh (sub.subset inList)
    simp [absent, ih rest]
  | @cons_cons xs ys p _ ih =>
    obtain ⟨fresh, rest⟩ := List.nodup_cons.mp unique
    rw [List.filter_cons_of_pos (by simp)]
    congr 1
    refine Eq.trans (List.filter_congr ?_) (ih rest)
    intro i hi
    have ne : i ≠ p := fun eq => fresh (eq ▸ hi)
    simp [ne]

/-- Under the committee fault bound, the canonical list always contains
enough honest keys for one exact signer bitmap. This is an existence proof,
not a test for which validators are faulty. -/
theorem honestQuorum (C : Committee) : ∃ q : Quorum C, ∀ p ∈ q, C.Honest p := by
  let good := fun p => decide (¬ C.faulty p = true)
  let honest := C.members.filter good
  let chosen := honest.take C.q
  have enough : C.q ≤ honest.length := by
    have total := List.length_eq_countP_add_countP C.faulty (l:=C.members)
    have bound := C.faultBound
    change C.members.length - (C.members.length-1)/3 ≤ (C.members.filter good).length
    rw [← List.countP_eq_length_filter]
    unfold good
    omega
  have sub : chosen.Sublist C.members :=
    (List.take_sublist C.q honest).trans List.filter_sublist
  have size : C.members.countP chosen.contains = C.q := by
    rw [List.countP_eq_length_filter, selected sub C.unique, List.length_take, Nat.min_eq_left enough]
  refine ⟨⟨chosen.contains, size⟩, ?_⟩
  intro p hp
  have picked := List.contains_iff_mem.mp (show chosen.contains p = true from hp.2)
  have inList : p ∈ honest := (List.take_sublist C.q honest).subset picked
  have eligible : good p = true := (List.mem_filter.mp inList).2
  simpa [good, Committee.Honest] using eligible

/-- A sufficient condition requiring no cooperation from faulty members.
Each honest timeout at the common view reports no lock or a checked lock
already covered by older evidence. The existing or eventually retained
matching ballots need not have a common arrival step. -/
theorem fromHonest (old : Rules H votes) (report : Nat → Option Nat)
    (signed : ∀ p ∈ C.members, C.Honest p → ∃ t, H.events p t = .timeout e (report p))
    (covered : ∀ p ∈ C.members, C.Honest p → ∀ u, report p = some u →
      (∃ a, PrepareQC H u a) ∧ ∃ z, u ≤ z ∧ z < e ∧ Certificate C votes z)
    (step : Nat → Nat) (available : Nat → Nat → Prop)
    (keep : ∀ p ∈ C.members, C.Honest p → ∀ t, step p ≤ t → votes p e ∨ available t p) :
    ∃ q : Quorum C, (∀ p ∈ q, C.Honest p) ∧ ∃ p ∈ q, ∀ t, step p ≤ t →
      let ballots := add C votes (fun i => i ∈ q ∧ available t i) e
      Rules H ballots ∧ Certificate C ballots e := by
  obtain ⟨q, honest⟩ := honestQuorum C
  have bounded : ∀ p ∈ q, Signer.rank (report p) ≤ e+1 := by
    intro p hp
    cases h : report p with
    | none => exact Nat.zero_le _
    | some u =>
      obtain ⟨z, le, lt, _⟩ := (covered p hp.1 (honest p hp) u h).2
      simp [Signer.rank]; omega
  let r : Reports H e :=
    ⟨q, report, fun p hp => signed p hp.1 (honest p hp), bounded⟩
  have ok : r.supported votes :=
    covered r.top r.member.1 (honest _ r.member)
  refine ⟨q, honest, afterLast old r ok q step (fun t i => i ∈ q ∧ available t i) ?_⟩
  intro p hp t late
  exact (keep p hp.1 (honest _ hp) t late).imp_right fun h => ⟨hp, h⟩

end Sumeragi.ExclusionFormation
