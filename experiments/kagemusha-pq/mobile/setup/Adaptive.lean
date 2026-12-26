import Endpoint

/-!
A coupling for the ideal mask evaluations, fixing the setup, the row point
and the transcript before the mask dot product. The next challenge may
be any function of this dot product. These statements do not equate the
earlier commitment digests when changing the private data.
-/
namespace Endpoint.Adaptive
open Lean.Grind
open scoped Classical
noncomputable section
variable {K : Type u} [Field K] {I : Type v} {A : Type w}

/-- Precisely the two excluded mask-face challenges in endpoint.rs. -/
def valid (t : K) := t ≠ 0 ∧ t ≠ 1

/-- The map is the identity on abort fibres. -/
def correction (t : K) : K := if valid t then (t-1)/t else 0

/-- Moving by scale 1 is the forward translation. Scale -1 is its inverse.
    Each direction recomputes the first message from its own argument. -/
def move (xs : List I) (w δ : I → K) (challenge : K → K)
    (scale : K) (m : I → K) : I → K :=
  let d := dot w m xs
  let t := challenge d
  fun i => m i + (scale * correction t) * δ i

variable (xs : List I) (w δ : I → K) (challenge : K → K)

/-- Every scalar move preserves d. In particular both the forward and
    reverse directions preserve the exact value, including abort fibres. -/
theorem unchanged (zero : dot w δ xs = 0) (scale : K) (m : I → K) :
    dot w (move xs w δ challenge scale m) xs = dot w m xs := by
  simp only [move, dot_add, zero]
  grind

/-- The branch and the challenge are the same in either direction. -/
theorem sameBranch (zero : dot w δ xs = 0) (scale : K) (m : I → K) :
    let old := challenge (dot w m xs)
    let new := challenge (dot w (move xs w δ challenge scale m) xs)
    new = old ∧ (valid new ↔ valid old) := by
  dsimp only
  rw [unchanged xs w δ challenge zero]
  exact ⟨rfl,Iff.rfl⟩

theorem abortIdentity (scale : K) (m : I → K)
    (abort : ¬ valid (challenge (dot w m xs))) :
    move xs w δ challenge scale m = m := by
  funext i
  simp only [move, correction, if_neg abort]
  grind

/-- Composition uses the challenge recomputed from the new mask. -/
theorem cancel (zero : dot w δ xs = 0) (scale : K) (m : I → K) :
    move xs w δ challenge (-scale) (move xs w δ challenge scale m) = m := by
  let m' := move xs w δ challenge scale m
  have same : dot w m' xs = dot w m xs := unchanged xs w δ challenge zero scale m
  change move xs w δ challenge (-scale) m' = m
  funext i
  change m' i + (-scale * correction (challenge (dot w m' xs))) * δ i = m i
  rw [same]
  simp only [m', move]
  grind

theorem inversePair (zero : dot w δ xs = 0) :
    let forward := move xs w δ challenge 1
    let reverse := move xs w δ challenge (-1)
    (∀ m, reverse (forward m) = m) ∧ (∀ m, forward (reverse m) = m) := by
  dsimp only
  constructor
  · exact cancel xs w δ challenge zero 1
  · intro m
    have h := cancel xs w δ challenge zero (-1) m
    have e : -(-1 : K) = 1 := by grind
    rw [e] at h
    exact h

/-- Explicit bijectivity on every fibre, including an empty one. -/
theorem fibreBijection (zero : dot w δ xs = 0) (d : K) :
    let forward := move xs w δ challenge 1
    let reverse := move xs w δ challenge (-1)
    (∀ m, dot w m xs = d → dot w (forward m) xs = d ∧ reverse (forward m) = m) ∧
    (∀ m, dot w m xs = d → dot w (reverse m) xs = d ∧ forward (reverse m) = m) := by
  obtain ⟨left, right⟩ := inversePair xs w δ challenge zero
  constructor
  · exact fun m hm => ⟨(unchanged xs w δ challenge zero 1 m).trans hm, left m⟩
  · exact fun m hm => ⟨(unchanged xs w δ challenge zero (-1) m).trans hm, right m⟩

def mixed (y m : I → K) (t : K) : I → K := fun i => blend (y i) (m i) t

/-- Both sides recompute the challenge. The target data are y + δ. -/
theorem sameVector (zero : dot w δ xs = 0) (y m : I → K)
    (ok : valid (challenge (dot w m xs))) :
    let m' := move xs w δ challenge 1 m
    mixed (fun i => y i + δ i) m' (challenge (dot w m' xs)) =
      mixed y m (challenge (dot w m xs)) := by
  dsimp only
  rw [unchanged xs w δ challenge zero]
  funext i
  simp only [mixed, move, correction, if_pos ok]
  have h := (translatedView w y m δ _ xs ok.1 zero).2 i
  have one : ∀ z : K, 1 * z = z := by intro z; grind
  rw [one]
  exact h

/-- The returned record preserves d and t even when the verifier aborts.
    The continuation may itself make adaptive choices using the current
    vector and all preceding messages but has no other secret input. -/
def observe (xs : List I) (w : I → K) (challenge : K → K)
    (next : K → K → (I → K) → A) (y m : I → K) : K × K × Option A :=
  let d := dot w m xs
  let t := challenge d
  (d, t, if valid t then some (next d t (mixed y m t)) else none)

theorem sameTranscript (zero : dot w δ xs = 0)
    (next : K → K → (I → K) → A) (y m : I → K) :
    observe xs w challenge next (fun i => y i + δ i)
        (move xs w δ challenge 1 m) =
    observe xs w challenge next y m := by
  by_cases ok : valid (challenge (dot w m xs))
  · have h := sameVector xs w δ challenge zero y m ok
    dsimp only at h
    rw [unchanged xs w δ challenge zero] at h
    simp only [observe, unchanged xs w δ challenge zero, if_pos ok, h]
  · simp only [observe, unchanged xs w δ challenge zero, if_neg ok]

theorem reverseTranscript (zero : dot w δ xs = 0)
    (next : K → K → (I → K) → A) (y m : I → K) :
    observe xs w challenge next y (move xs w δ challenge (-1) m) =
    observe xs w challenge next (fun i => y i + δ i) m := by
  have h := sameTranscript xs w δ challenge zero next y (move xs w δ challenge (-1) m)
  rw [(inversePair xs w δ challenge zero).2 m] at h
  exact h.symm

/-- A uniform enumeration has the same multiplicity on each mask.
    The weaker hypothesis used here permits a different multiplicity
    for each value of d, including zero outside a specified fibre. -/
theorem reindex (zero : dot w δ xs = 0) (masks : List (I → K))
    (uniform : ∀ a b, dot w a xs = dot w b xs → masks.count a = masks.count b) :
    (masks.map (move xs w δ challenge 1)).Perm masks := by
  obtain ⟨left, right⟩ := inversePair xs w δ challenge zero
  apply List.perm_iff_count.mpr
  intro a
  refine Eq.trans ?_ (uniform (move xs w δ challenge (-1) a) a
    (unchanged xs w δ challenge zero (-1) a))
  rw [List.count_eq_countP, List.count_eq_countP, List.countP_map]
  apply List.countP_congr
  intro b _
  simp only [Function.comp_apply, beq_iff_eq]
  constructor
  · intro h
    rw [← h, left]
  · intro h
    rw [h, right]

/-- The complete list of observations has the same multiplicities
    for y and y + δ. This includes failure responses. -/
theorem sameLaw (zero : dot w δ xs = 0) (masks : List (I → K))
    (uniform : ∀ a b, dot w a xs = dot w b xs → masks.count a = masks.count b)
    (next : K → K → (I → K) → A) (y : I → K) :
    (masks.map (observe xs w challenge next (fun i => y i + δ i))).Perm
     (masks.map (observe xs w challenge next y)) := by
  have h := (reindex xs w δ challenge zero masks uniform).symm.map
    (observe xs w challenge next (fun i => y i + δ i))
  rw [List.map_map] at h
  have agree :
      observe xs w challenge next (fun i => y i + δ i) ∘ move xs w δ challenge 1 =
      observe xs w challenge next y := by
    funext m
    exact sameTranscript xs w δ challenge zero next y m
  rw [agree] at h
  exact h

/-- Every Boolean event on d, t, abort and continuation has equal counts. -/
theorem eventCount (zero : dot w δ xs = 0) (masks : List (I → K))
    (uniform : ∀ a b, dot w a xs = dot w b xs → masks.count a = masks.count b)
    (next : K → K → (I → K) → A) (y : I → K) (p : K × K × Option A → Bool) :
    (masks.map (observe xs w challenge next (fun i => y i + δ i))).countP p =
    (masks.map (observe xs w challenge next y)).countP p :=
  List.Perm.countP_eq p (sameLaw xs w δ challenge zero masks uniform next y)

#print axioms reindex
#print axioms sameLaw
#print axioms eventCount
#print axioms unchanged
#print axioms sameBranch
#print axioms abortIdentity
#print axioms cancel
#print axioms inversePair
#print axioms fibreBijection
#print axioms sameVector
#print axioms sameTranscript
#print axioms reverseTranscript
end
end Endpoint.Adaptive
