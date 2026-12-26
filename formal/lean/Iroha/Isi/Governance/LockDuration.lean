import Iroha.Isi.Governance.Ballots

/-!
# How long the lock of a citizen referendum may last

A ballot has a shortest lock, which the signed read reports, and in a citizen referendum a longest
one. The shortest lock is exact: it says the same as the duration rules of a ballot. It only falls
while the window runs, and the longest lock does not move with the height. So a ballot that was built
for one block is still in range in every later block of the window. The longest lock is never below
the shortest one, and a longer lock would add no weight.
-/

namespace Iroha.Isi.Governance.Public
variable {P : Type}

/-- The reported minimum is what the handlers ask: one conviction step, a lock until the referendum
ends, and for an update no shorter duration and no earlier expiry than the retained lock. -/
theorem shortest_exact (p : Policy) (hEnd height d : Nat) (prev : Option Lock) :
    shortestLock p hEnd height prev ≤ d ↔
      p.step ≤ d ∧ hEnd ≤ height + d ∧
        ∀ k, prev = some k → k.duration ≤ d ∧ k.expiry ≤ height + d := by
  cases prev with
  | none =>
    simp only [shortestLock, Option.map_none, Option.getD_none]
    constructor
    · intro h; exact ⟨by omega, by omega, fun _ h => by cases h⟩
    · rintro ⟨h₁, h₂, _⟩; omega
  | some k =>
    simp only [shortestLock, Option.map_some, Option.getD_some]
    constructor
    · intro h; exact ⟨by omega, by omega, fun _ h => by cases h; omega⟩
    · rintro ⟨h₁, h₂, h₃⟩
      have := h₃ k rfl
      omega

/-- The minimum never rises while the window runs. -/
theorem shortest_falls (p : Policy) (hEnd : Nat) {height later : Nat} (h : height ≤ later)
    (prev : Option Lock) : shortestLock p hEnd later prev ≤ shortestLock p hEnd height prev := by
  cases prev <;> simp only [shortestLock, Option.map_none, Option.map_some, Option.getD_none,
    Option.getD_some] <;> omega

/-- The lock expires no later than its duration from now. Ballots store it so, and the height only
grows (`Dated` in `CitizenBonds`). -/
def Lock.dated (k : Lock) (height : Nat) : Prop := k.expiry ≤ height + k.duration

/-- At every height of the window the limit allows the reported minimum, for a first ballot and for
a raise. -/
theorem shortest_allowed (p : Policy) {f : Referendum} {height : Nat} (hh : f.hStart ≤ height)
    {prev : Option Lock} (hd : ∀ k, prev = some k → k.dated height) :
    shortestLock p f.hEnd height prev ≤ longestLock p f prev := by
  cases prev with
  | none =>
    simp only [shortestLock, longestLock, Option.map_none, Option.getD_none]
    omega
  | some k =>
    have h₁ : k.expiry ≤ height + k.duration := hd k rfl
    simp only [shortestLock, longestLock, Option.map_none, Option.map_some, Option.getD_none,
      Option.getD_some]
    omega

/-- A range read at one height still holds at every later height of the window. -/
theorem range_lasts (p : Policy) (f : Referendum) {height later d : Nat} (h : height ≤ later)
    {prev : Option Lock} (h₁ : shortestLock p f.hEnd height prev ≤ d) (h₂ : d ≤ longestLock p f prev) :
    shortestLock p f.hEnd later prev ≤ d ∧ d ≤ longestLock p f prev :=
  ⟨Nat.le_trans (shortest_falls p f.hEnd h prev) h₁, h₂⟩

/-- `s` when only blocks have passed. -/
def at' (s : State P) (later : Nat) : State P := { s with height := later }

theorem cast_ok (p : Policy) (s : State P) (a : AccountId) (b : Ballot) (d : Nat) :
    actionOk .cast p s a b d = true ↔ s.locks.get (b.rid, a) = none := by
  unfold actionOk
  cases s.locks.get (b.rid, a) <;> simp

theorem update_ok (p : Policy) (s : State P) (a : AccountId) (b : Ballot) (d : Nat) :
    actionOk .update p s a b d = true ↔ ∃ k, s.locks.get (b.rid, a) = some k ∧
      (k.valid p && k.owner == a && k.direction == d && k.slashed == 0) = true ∧
      s.height + b.duration ≤ u64Max ∧
      extends' k b.amount b.duration (s.height + b.duration) = true := by
  unfold actionOk
  cases s.locks.get (b.rid, a) with
  | none => exact ⟨fun h => (by cases h), fun ⟨_, h, _⟩ => (by cases h)⟩
  | some k =>
    rw [Bool.and_eq_true, Bool.and_eq_true, decide_eq_true_eq]
    exact ⟨fun ⟨⟨h₁, h₂⟩, h₃⟩ => ⟨k, rfl, h₁, h₂, h₃⟩,
      fun ⟨_, he, h₁, h₂, h₃⟩ => Option.some.inj he ▸ ⟨⟨h₁, h₂⟩, h₃⟩⟩

theorem extends_iff (k : Lock) (q d e : Nat) : extends' k q d e = true ↔
    (k.amount ≤ q ∧ k.duration ≤ d ∧ k.expiry ≤ e) ∧ (q ≠ k.amount ∨ e ≠ k.expiry) := by
  simp only [extends', Bool.and_eq_true, decide_eq_true_eq, Bool.not_eq_true',
    Bool.and_eq_false_iff, beq_eq_false_iff_ne, ne_eq]

theorem extends_lasts {k : Lock} {q d height later : Nat} (h : height ≤ later)
    (hx : extends' k q d (height + d) = true) : extends' k q d (later + d) = true := by
  rw [extends_iff] at hx ⊢
  omega

/-- A ballot that satisfies every rule of its referendum in one block satisfies them in each later
block of the window, if nothing but the height has changed. The rules are those of both rights and
both actions, the limit included. -/
theorem ballot_lasts {r : Right} {act : Action} {a : AccountId} {b : Ballot} {s : State P}
    {f : Referendum} {p : Policy} (h : ∀ g ∈ policyChecks r act a b s f p, g.1 = true)
    {later : Nat} (hl : s.height ≤ later) (he : later ≤ f.hEnd)
    (hu : later + b.duration ≤ u64Max) :
    ∀ g ∈ policyChecks r act a b (at' s later) f p, g.1 = true := by
  simp only [policyChecks, List.forall_mem_cons] at h ⊢
  obtain ⟨h₁, h₂, h₃, h₄, h₅, ha, h₆, h₇, h₈, hw, h₉, _, hc, h₀⟩ := h
  have hw := of_decide_eq_true hw
  have hc := of_decide_eq_true hc
  refine ⟨h₁, h₂, h₃, h₄, h₅, ?_, h₆, h₇, h₈, decide_eq_true ⟨Nat.le_trans hw.1 hl, he⟩, h₉,
    decide_eq_true hu, decide_eq_true (Nat.le_trans hc (Nat.add_le_add_right hl _)), h₀⟩
  cases act with
  | cast => rw [cast_ok] at ha ⊢; exact ha
  | update =>
    rw [update_ok] at ha ⊢
    obtain ⟨k, hg, hk, _, hx⟩ := ha
    exact ⟨k, hg, hk, hu, extends_lasts hl hx⟩

/-- A voter with an unslashed lock can raise the bond at the reported minimum in every block of the
window, however long the retained lock is. -/
theorem raise_allowed {p : Policy} {s : State P} {a : AccountId} {b : Ballot} {k : Lock}
    {f : Referendum} (hk : s.locks.get (b.rid, a) = some k) (hv : k.valid p = true)
    (ho : k.owner = a) (hs : k.slashed = 0) (hq : k.amount < b.amount)
    (hh : f.hStart ≤ s.height) (ht : k.dated s.height)
    (hd : b.duration = shortestLock p f.hEnd s.height (some k))
    (hu : s.height + b.duration ≤ u64Max) :
    actionOk .update p s a b (direction .update s a b) = true ∧
      lockOk .citizenship p f s a b = true ∧ p.step ≤ b.duration ∧
      f.hEnd ≤ s.height + b.duration := by
  obtain ⟨h₁, h₂, h₃⟩ := (shortest_exact p f.hEnd s.height b.duration (some k)).1 (by omega)
  obtain ⟨h₄, h₅⟩ := h₃ k rfl
  refine ⟨?_, ?_, h₁, h₂⟩
  · have hd' : direction .update s a b = k.direction := by simp [direction, hk]
    rw [update_ok]
    exact ⟨k, hk, by simp [hv, ho, hs, hd'], hu,
      (extends_iff ..).2 ⟨⟨Nat.le_of_lt hq, h₄, h₅⟩, .inl (Nat.ne_of_gt hq)⟩⟩
  · simp only [lockOk, hk, decide_eq_true_eq, hd]
    exact shortest_allowed p hh fun _ h => Option.some.inj h ▸ ht

/-- A longer lock than the longest allowed one counts the same. -/
theorem longer_adds_nothing {p : Policy} (hv : p.valid = true) {q d : Nat} {f : Referendum}
    {prev : Option Lock} (hu : d ≤ u64Max) (h : longestLock p f prev ≤ d) :
    p.weight q d = p.weight q (longestLock p f prev) := by
  have hp : 0 < p.step ∧ 0 < p.maxConviction := by
    simp only [Policy.valid, Bool.and_eq_true, decide_eq_true_eq] at hv
    omega
  have hf : p.fullConviction ≤ longestLock p f prev :=
    Nat.le_trans (Nat.le_max_left _ _) (Nat.le_max_left _ _)
  have key : ∀ x, (p.maxConviction - 1) * p.step ≤ x →
      min (x / p.step + 1) p.maxConviction = p.maxConviction := fun x hx => by
    have := (Nat.le_div_iff_mul_le hp.1).2 hx
    omega
  by_cases hs : (p.maxConviction - 1) * p.step ≤ u64Max
  · have he : p.fullConviction = (p.maxConviction - 1) * p.step := Nat.min_eq_left hs
    simp only [Policy.weight, key d (by omega), key (longestLock p f prev) (by omega)]
  · have he : p.fullConviction = u64Max := Nat.min_eq_right (by omega)
    rw [show d = longestLock p f prev by omega]

/-- The one limit of a referendum, from its window and its policy alone. -/
def longestIn (f : Referendum) (p : Policy) : Nat := longestLock p f none

/-- A retained lock within the limit does not move it. -/
theorem longest_fixed {p : Policy} {f : Referendum} {k : Lock} (h : k.duration ≤ longestIn f p) :
    longestLock p f (some k) = longestIn f p := by
  simp only [longestIn, longestLock, Option.map_some, Option.map_none, Option.getD_some,
    Option.getD_none] at h ⊢
  omega

/-- An accepted ballot by citizenship is within the limit. -/
theorem vote_longest {K : Kernel P} {n : Names} {act : Action} {a : AccountId} {b : Ballot}
    {w w' : World (State P)} (h : (vote K n .citizenship act a b).run w = .ok ((), w')) :
    ∃ f p k, w.fam.referenda b.rid = some f ∧ policyOf w.fam b.rid = some p ∧
      w'.fam.locks.get (b.rid, a) = some k ∧ k.duration = b.duration ∧
      k.duration ≤ longestLock p f (w.fam.locks.get (b.rid, a)) := by
  obtain ⟨f, p, hf, hp, hk, pol, l, rfl⟩ := vote_policy h
  have h₁ := hk (lockOk .citizenship p f w.fam a b, .policy) (by simp [policyChecks])
  simp only [lockOk, decide_eq_true_eq] at h₁
  exact ⟨f, p, _, hf, hp, by simp [voted, Table.get_set]; rfl, rfl, h₁⟩

/-- An accepted ballot stores a lock that expires its duration after this block, not later. -/
theorem vote_dated {K : Kernel P} {n : Names} {r : Right} {act : Action} {a : AccountId}
    {b : Ballot} {w w' : World (State P)} (h : (vote K n r act a b).run w = .ok ((), w')) :
    ∃ k, w'.fam.locks.get (b.rid, a) = some k ∧ k.duration = b.duration ∧
      k.expiry = w.fam.height + k.duration := by
  obtain ⟨f, p, _, _, hk, pol, l, rfl⟩ := vote_policy h
  refine ⟨_, by simp [voted, Table.get_set]; rfl, rfl, ?_⟩
  have ha := hk (actionOk act p w.fam a b (direction act w.fam a b), .alreadyExists)
    (by simp [policyChecks])
  show max _ (w.fam.height + b.duration) = w.fam.height + b.duration
  refine Nat.max_eq_right ?_
  cases act with
  | cast =>
    show ((w.fam.locks.get (b.rid, a)).map Lock.expiry).getD 0 ≤ _
    rw [(cast_ok ..).1 ha]
    exact Nat.zero_le _
  | update =>
    obtain ⟨k, hg, _, _, hx⟩ := (update_ok ..).1 ha
    show ((w.fam.locks.get (b.rid, a)).map Lock.expiry).getD 0 ≤ _
    rw [hg]
    exact ((extends_iff ..).1 hx).1.2.2

end Iroha.Isi.Governance.Public
