import FastpqFundedLeaf

/-! Extensional model of the occupied intervals in FundedPaths::allocate.
For every occupied index, stop stores the inclusive end returned by the
predecessor search. Inserting a point extends its left neighbour to the
end of its right neighbour. At the last index the search wraps, but the
two intervals at opposite ends of the tree are never coalesced.

The result covers an arbitrary number of keys. The model follows successful
reservations and projects logical intervals, with the same lookup charges,
probe bound and ordered key input as the funded code.
TODO: prove the representation invariant of the mutable AVL arena, including
rebalancing, recycled nodes and physical counter writes on refusal. -/
namespace Fastpq.Security.FundedIntervals
open NoritoProof (Bytes)
set_option maxHeartbeats 1400000
set_option maxRecDepth 8192

def top : Nat := 4294967295

structure Table where
  path : Bytes → Option Nat
  raw : Nat → Option Bytes
  stop : Nat → Nat
  steps : Nat

def empty : Table := ⟨fun _ => none,fun _ => none,id,0⟩

structure Valid (t : Table) : Prop where
  inverse : ∀ k p, t.path k = some p ↔ t.raw p = some k
  extent : ∀ p k, t.raw p = some k →
    p ≤ t.stop p ∧ t.stop p ≤ top ∧ t.raw (t.stop p + 1) = none ∧
    ∀ j, p ≤ j → j ≤ t.stop p → t.raw j ≠ none

theorem initial : Valid empty := by
  constructor <;> simp [empty]

def upper (t : Table) (p : Nat) :=
  if t.raw (p+1) = none then p else t.stop (p+1)

def insert (t : Table) (k : Bytes) (p charge : Nat) : Table :=
  { path := fun a => if a = k then some p else t.path a
    raw := fun j => if j = p then some k else t.raw j
    stop := fun j => if j = p ∨ t.stop j + 1 = p then upper t p else t.stop j
    steps := t.steps + charge }

private theorem suffix_ok {t : Table} (ok : Valid t) {p : Nat} (fit : p ≤ top) :
    p ≤ upper t p ∧ upper t p ≤ top ∧ t.raw (upper t p + 1) = none ∧
    ∀ j, p < j → j ≤ upper t p → t.raw j ≠ none := by
  cases h : t.raw (p+1) with
  | none => simp [upper,h,fit]; intros; omega
  | some k =>
    obtain ⟨a,b,c,d⟩ := ok.extent _ _ h
    simp only [upper,h,reduceCtorEq,↓reduceIte]
    exact ⟨by omega,b,c,d⟩

theorem inserted {t : Table} (ok : Valid t) {k p charge}
    (fresh : t.path k = none) (vacant : t.raw p = none) (fit : p ≤ top) :
    Valid (insert t k p charge) := by
  constructor
  · intro key addr
    by_cases s : key = k
    · subst key
      by_cases a : addr = p
      · simp [insert,a]
      · simp [insert,a,Ne.symm a,fresh,← ok.inverse]
    · by_cases a : addr = p
      · simp [insert,a,s,Ne.symm s,ok.inverse,vacant]
      · simp [insert,a,s,ok.inverse]
  · intro i key atKey
    obtain ⟨lo,hi,gap,span⟩ := suffix_ok ok fit
    by_cases a : i = p
    · subst i
      simp only [insert,true_or,↓reduceIte]
      refine ⟨lo,hi,by split <;> first | omega | exact gap,?_⟩
      intro j h u
      split
      · simp
      · apply span j (by omega) u
    simp only [insert,a,↓reduceIte] at atKey
    obtain ⟨b,c,d,e⟩ := ok.extent _ _ atKey
    by_cases link : t.stop i + 1 = p
    · simp only [insert,link,or_true,↓reduceIte]
      refine ⟨by omega,hi,by split <;> first | omega | exact gap,?_⟩
      intro j h u
      split
      · simp
      · by_cases before : j < p
        · exact e j h (by omega)
        · exact span j (by omega) u
    · simp only [insert,a,link,or_self,↓reduceIte]
      refine ⟨b,c,d,?_⟩
      intro j h u
      split
      · simp
      · exact e _ h u

/-- The first lookup is the inclusive predecessor. Only overflow of
its end word charges the lookup of the minimum interval. -/
def candidate (t : Table) (b : Nat) : Option (Nat × Nat) :=
  if t.raw b = none then some (b,3)
  else if t.stop b < top then some (t.stop b + 1,3)
  else if t.raw 0 = none then some (0,4)
  else if t.stop 0 < top then some (t.stop 0 + 1,4)
  else none

def distance (b p : Nat) := if b ≤ p then p - b else top + 1 - b + p

/-- No earlier index in cyclic probe order is available. -/
theorem first_free {t : Table} (ok : Valid t) {b p charge} (fit : b ≤ top)
    (h : candidate t b = some (p,charge)) :
    t.raw p = none ∧ p ≤ top ∧ (charge = 3 ∨ charge = 4) ∧
    ∀ j, j ≤ top → distance b j < distance b p → t.raw j ≠ none := by
  unfold candidate at h
  cases hb : t.raw b with
  | none =>
    simp [hb] at h
    obtain ⟨rfl,rfl⟩ := h
    exact ⟨hb,fit,.inl rfl,by simp [distance]⟩
  | some k =>
    obtain ⟨low,high,gap,filled⟩ := ok.extent _ _ hb
    simp only [hb,reduceCtorEq,↓reduceIte] at h
    split at h
    · cases h
      refine ⟨gap,by omega,.inl rfl,?_⟩
      intro j hj prior
      unfold distance at prior
      split at prior <;> split at prior <;> exact filled j (by omega) (by omega)
    · cases hz : t.raw 0 with
      | none =>
        simp [hz] at h
        obtain ⟨rfl,rfl⟩ := h
        refine ⟨hz,by unfold top; decide,.inr rfl,?_⟩
        intro j hj prior
        unfold distance at prior
        split at prior <;> split at prior <;> exact filled j (by omega) (by omega)
      | some a =>
        obtain ⟨_,_,hole,wrapped⟩ := ok.extent _ _ hz
        simp only [hz,reduceCtorEq,↓reduceIte] at h
        split at h
        · cases h
          refine ⟨hole,by omega,.inr rfl,?_⟩
          intro j hj prior
          by_cases after : b ≤ j
          · exact filled j after (by omega)
          · apply wrapped j (Nat.zero_le j)
            unfold distance at prior
            split at prior <;> split at prior <;> omega
        · contradiction

def place (t : Table) (k : Bytes) (b : UInt32) (count limit : Nat) : Option Table :=
  if (t.path k).isSome then some t else
    (candidate t b.toNat).bind fun (p,cost) =>
      if distance b.toNat p < count ∧ t.steps + cost ≤ limit ∧ t.steps + cost < 2^64
      then some (insert t k p cost) else none

theorem placed {t : Table} (ok : Valid t) {k b count limit out}
    (pass : place t k b count limit = some out) :
    Valid out ∧ (∀ key, (out.path key).isSome = true ↔ key = k ∨ (t.path key).isSome = true) ∧
      (∀ key p, t.path key = some p → out.path key = some p) := by
  by_cases prior : (t.path k).isSome = true
  · simp [place,prior] at pass
    subst out
    refine ⟨ok,fun key => ?_,fun _ _ h => h⟩
    by_cases he : key = k <;> simp [he,prior]
  have fresh : t.path k = none := by simpa using prior
  simp only [place,fresh,Option.isSome_none,Bool.false_eq_true,↓reduceIte] at pass
  obtain ⟨⟨p,cost⟩,chosen,rest⟩ := Option.bind_eq_some_iff.mp pass
  obtain ⟨free,fit,_⟩ := first_free ok (show b.toNat ≤ top from Nat.le_of_lt_succ b.toNat_lt) chosen
  split at rest <;> cases rest
  refine ⟨inserted ok fresh free fit,fun key => ?_,?_⟩
  · by_cases he : key = k <;> simp [insert,he]
  · intro key addr h
    have ne : key ≠ k := by rintro rfl; simp [fresh] at h
    simp [insert,ne,h]

end Fastpq.Security.FundedIntervals
