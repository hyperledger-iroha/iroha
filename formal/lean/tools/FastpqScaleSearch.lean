import FastpqScaleCursor

/-! The scale lookup in `execution_effect/funded_preparation.rs` uses
`core::slice::binary_search_by`. Equality advances the lower bound.
On an odd-sized interval the left branch retains the midpoint.
The comparison may use the typed order of assets, independent of
the lexicographic order on their complete serialized names. -/
namespace Fastpq.Security.ScaleSearch
open NoritoProof (Bytes)
open FundedScales (Item combine merge compact sort table scale)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

/-- `le x y` represents `x.cmp(y) != Greater`. -/
abbrev Compare := Bytes → Bytes → Bool

def StrictBy (le : Compare) (xs : List Item) := xs.Pairwise fun x y =>
  le x.1 y.1 = true ∧ le y.1 x.1 = false

def Grouped (le : Compare) (xs : List Item) := xs.Pairwise fun x y =>
  x.1 = y.1 ∨ (le x.1 y.1 = true ∧ le y.1 x.1 = false)

def search (le : Compare) (xs : List Item) (key : Bytes) :
    Nat → Nat → Nat → Option (Except Nat Nat)
  | 0, _, _ => none
  | fuel + 1, base, size => do
    if 1 < size then
      let mid := base + size / 2
      let pivot ← xs[mid]?
      let start := if le pivot.1 key then mid else base
      search le xs key fuel start (size - size / 2)
    else
      let last ← xs[base]?
      if last.1 = key then return .ok base
      return .error (if le last.1 key then base + 1 else base)

def run (le : Compare) (xs : List Item) (key : Bytes) : Option (Except Nat Nat) :=
  if xs.length = 0 then some (.error 0)
  else search le xs key xs.length 0 xs.length

private theorem direction {le xs key s j} (refl : ∀ a, le a a = true)
    (strict : StrictBy le xs) (hit : xs[j]? = some (key,s))
    (i : Nat) (hi : i < xs.length) : le xs[i].1 key = true ↔ i ≤ j := by
  obtain ⟨hj,e⟩ := List.getElem?_eq_some_iff.mp hit
  have ord := List.pairwise_iff_getElem.mp strict
  by_cases lt : i < j
  · have h := (ord i j hi hj lt).1
    rw [e] at h
    exact iff_of_true h (Nat.le_of_lt lt)
  by_cases eq : i = j
  · subst i
    simp [e,refl]
  have h := (ord j i hj hi (by omega)).2
  rw [e] at h
  exact iff_of_false (by simp [h]) (by omega)

private theorem retains {le xs key s j} (refl : ∀ a, le a a = true)
    (strict : StrictBy le xs) (hit : xs[j]? = some (key,s))
    (fuel base size : Nat) (lo : base ≤ j) (hi : j < base + size)
    (valid : base + size ≤ xs.length) (enough : size ≤ fuel) :
    search le xs key fuel base size = some (.ok j) := by
  induction fuel generalizing base size with
  | zero => omega
  | succ fuel ih =>
    rw [search]
    by_cases large : 1 < size
    · have idx : base + size / 2 < xs.length := by omega
      simp only [large,↓reduceIte,List.getElem?_eq_getElem idx,
        Option.bind_eq_bind,Option.bind_some,direction refl strict hit _ idx]
      split <;> exact ih _ (size - size / 2) (by omega) (by omega) (by omega) (by omega)
    · have eq : base = j := by omega
      subst base
      simp [large,hit]

theorem found {le xs key s j} (refl : ∀ a, le a a = true)
    (strict : StrictBy le xs) (hit : xs[j]? = some (key,s)) :
    run le xs key = some (.ok j) := by
  have hj := (List.getElem?_eq_some_iff.mp hit).choose
  unfold run
  split
  · omega
  exact retains refl strict hit _ _ _ (by omega) (by omega) (by omega) (by omega)

private theorem merged {le : Compare} (x : Item) (xs : List Item)
    (h : Grouped le (x :: xs)) : StrictBy le (merge x xs) := by
  induction xs generalizing x with
  | nil => simp [StrictBy,merge]
  | cons y ys ih =>
    obtain ⟨left,rest⟩ := List.pairwise_cons.mp h
    obtain ⟨right,tail⟩ := List.pairwise_cons.mp rest
    rw [merge]
    split
    · exact ih _ (List.pairwise_cons.mpr
        ⟨fun z hz => left z (List.mem_cons_of_mem _ hz),tail⟩)
    · rename_i ne
      have xy := (left y List.mem_cons_self).resolve_left ne
      refine List.pairwise_cons.mpr ⟨?_,ih y rest⟩
      intro z hz
      have old : z ∈ y :: ys := FundedScales.member (xs := y :: ys) hz
      rcases List.mem_cons.mp old with rfl|m
      · exact xy
      refine (left z (List.mem_cons_of_mem _ m)).resolve_left ?_
      intro eq
      rcases right z m with e|⟨e,_⟩
      · exact ne (eq.trans e.symm)
      · rw [← eq,xy.2] at e
        contradiction

theorem compressed {le xs} (ordered : Grouped le xs) : StrictBy le (compact xs) := by
  cases xs with
  | nil => simp [compact,StrictBy]
  | cons x xs => exact merged x xs ordered

theorem separate {le xs} (ordered : StrictBy le xs) : FundedScales.Separate xs := by
  apply List.Pairwise.imp _ ordered
  intro x y h eq
  obtain ⟨a,b⟩ := h
  rw [eq] at a b
  simp [a] at b

/-- For every order respecting the asset comparator and every permutation
of the input, the `expect` lookup for an original effect succeeds. -/
theorem census {le xs ys key s} (refl : ∀ a, le a a = true)
    (ordered : Grouped le ys) (p : xs.Perm ys) (hit : (key,s) ∈ xs) :
    ∃ states i, ScaleCursor.run ys = some states ∧ run le states key = some (.ok i) ∧
      states[i]? = some (key,scale xs key) := by
  have strict := compressed ordered
  have unique := separate strict
  obtain ⟨v,m,_⟩ := FundedScales.dominates (p.mem_iff.mp hit)
  have eq := FundedScales.grouped (fun _ => p.mem_iff) unique key
  rw [FundedScales.read unique m] at eq
  obtain ⟨i,hi⟩ := List.mem_iff_getElem?.mp m
  refine ⟨_,i,ScaleCursor.compacted ys,found refl strict hi,?_⟩
  rw [← eq]
  exact hi

def bytes : Compare := fun x y => decide (x ≤ y)

theorem lookup {xs key s} (hit : (key,s) ∈ xs) :
    ∃ i, run bytes (table xs) key = some (.ok i) ∧
      (table xs)[i]? = some (key,scale xs key) := by
  have ordered : Grouped bytes (sort xs) := by
    apply List.Pairwise.imp _ (FundedScales.sorted xs)
    intro x y h
    by_cases eq : x.1 = y.1
    · exact Or.inl eq
    have gt : ¬ y.1 ≤ x.1 := fun b => eq (Std.le_antisymm h b)
    exact Or.inr ⟨decide_eq_true h,decide_eq_false gt⟩
  have p : xs.Perm (sort xs) := (List.mergeSort_perm _ _).symm
  obtain ⟨states,i,done,ok,val⟩ := census (by intro a; simp [bytes]) ordered p hit
  rw [ScaleCursor.built] at done
  cases done
  exact ⟨i,ok,val⟩

end Fastpq.Security.ScaleSearch
