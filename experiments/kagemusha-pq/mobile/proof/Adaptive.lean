import Uniform

/-!
Deterministic adaptive observations of a single finite uniform mask.
The experiment is always run from the start. A proposed path is used
only to describe a subset of the original mask space.
-/

namespace UniformMask.Adaptive
open Lean.Grind

variable {M : Type u} {I : Type v} {T : Type w} {Y : Type z} [AddCommGroup M]

section FixedPath

/-- A single complete transcript, certified at once for all private inputs.
The observation space can be chosen separately for each transcript. -/
structure Certificate (run : I → M → T) (t : T) (Y : Type z) [AddCommGroup Y] where
  joint : Projection M Y
  offset : I → Y
  wanted : Y
  event : ∀ i m, run i m = t ↔ joint.observe (offset i) m = wanted

variable [AddCommGroup Y] {run : I → M → T} {t : T} (c : Certificate run t Y)

/-- Shift the entire mask, retaining the transcript but changing the input. -/
theorem Certificate.translate_iff (i j : I) (δ : M)
    (h : c.joint.L δ = (c.wanted - c.offset j) - (c.wanted - c.offset i)) (m : M) :
    run i m = t ↔ run j (m + δ) = t := by
  rw [c.event, c.event]
  exact c.joint.translation _ _ _ _ δ h m

/-- Explicit bijection on the masks giving this transcript. -/
def Certificate.pathMap (i j : I) (δ : M)
    (h : c.joint.L δ = (c.wanted - c.offset j) - (c.wanted - c.offset i)) :
    Bijection {m // run i m = t} {m // run j m = t} where
  forward m := ⟨m.val + δ, (c.translate_iff i j δ h _).mp m.property⟩
  backward m := ⟨m.val - δ, (c.translate_iff i j δ h _).mpr
    (by rw [AddCommGroup.sub_add_cancel]; exact m.property)⟩
  left _ := Subtype.ext AddCommGroup.add_sub_cancel
  right _ := Subtype.ext AddCommGroup.sub_add_cancel

include c in
theorem Certificate.bijection (i j : I) :
    Nonempty (Bijection {m // run i m = t} {m // run j m = t}) := by
  obtain ⟨δ,h⟩ := c.joint.onto ((c.wanted - c.offset j) - (c.wanted - c.offset i))
  exact ⟨c.pathMap i j δ h⟩

theorem Certificate.count_fiber [BEq T] [LawfulBEq T] [DecidableEq Y]
    (s : Enumeration M) (i : I) :
    (s.values.map (run i)).count t =
      (s.values.map (c.joint.observe (c.offset i))).count c.wanted := by
  simp only [List.count_eq_countP, List.countP_map]
  apply List.countP_congr
  intro m _
  simpa only [Function.comp_apply, beq_iff_eq] using c.event i m

include c in
/-- Equal numerators with the same nonzero denominator give equal finite
probabilities. Only this path needs a certificate. -/
theorem Certificate.path_count [BEq T] [LawfulBEq T] (s : Enumeration M) (i j : I) :
    (s.values.map (run i)).count t = (s.values.map (run j)).count t := by
  classical
  rw [c.count_fiber s i, c.count_fiber s j]
  exact c.joint.equal_count s _ _ _ _

theorem denominator (s : Enumeration M) : 0 < s.values.length :=
  List.length_pos_of_mem (s.all (0 : M))

include c in
theorem Certificate.path_mass [BEq T] [LawfulBEq T] (s : Enumeration M)
    (ys : Enumeration Y) (i : I) :
    s.values.length = (s.values.map (run i)).count t * ys.values.length := by
  classical
  rw [c.count_fiber s i]
  exact c.joint.normalization s ys _ _

/-- Certificates for every transcript suffice. The joint dimension, operator
and target may vary from path to path. -/
theorem full_law (run : I → M → T) (obs : T → Type z)
    [∀ t, AddCommGroup (obs t)] (cover : ∀ t, Certificate run t (obs t))
    (s : Enumeration M) (i j : I) :
    (s.values.map (run i)).Perm (s.values.map (run j)) := by
  classical
  exact List.perm_iff_count.mpr (fun t => (cover t).path_count s i j)

end FixedPath

section Interaction
variable [AddCommGroup Y]

/-- The public choice of a row fixes its linear part and its offset function.
Only the latter is applied to the private input. -/
structure Query (M : Type u) (I : Type v) (Y : Type z)
    [AddCommGroup M] [AddCommGroup Y] where
  linear : M → Y
  additive : ∀ m n, linear (m+n) = linear m + linear n
  offset : I → Y

def Query.answer (q : Query M I Y) (i : I) (m : M) := q.linear m + q.offset i

/-- The continuation sees exactly the previous public answer. History can
be captured in the continuation, including a public stopping rule. -/
inductive Strategy (M : Type u) (I : Type v) (Y : Type z)
    [AddCommGroup M] [AddCommGroup Y] where
  | stop
  | ask (q : Query M I Y) (next : Y → Strategy M I Y)

/-- One mask draw for the whole interaction. -/
def Strategy.run : Strategy M I Y → I → M → List Y
  | .stop, _, _ => []
  | .ask q next, i, m => q.answer i m :: (next (q.answer i m)).run i m

abbrev Row (M : Type u) (I : Type v) (Y : Type z)
    [AddCommGroup M] [AddCommGroup Y] := Query M I Y × Y

/-- Follow only the proposed transcript. Impossible lengths give none. -/
def Strategy.rows : Strategy M I Y → List Y → Option (List (Row M I Y))
  | .stop, [] => some []
  | .ask q next, y :: t => ((next y).rows t).map ((q,y) :: ·)
  | _, _ => none

def matchesRows (i : I) (m : M) : Option (List (Row M I Y)) → Prop
  | none => False
  | some rows => ∀ r ∈ rows, r.1.answer i m = r.2

private theorem matches_cons (i : I) (m : M) (q : Query M I Y) (y : Y)
    (rs : Option (List (Row M I Y))) :
    matchesRows i m (rs.map ((q,y) :: ·)) ↔
      q.answer i m = y ∧ matchesRows i m rs := by
  cases rs <;> simp [matchesRows]

/-- This induction proves the event identity in both directions even though
the strategy chooses each successive row from previous answers. -/
theorem Strategy.run_iff (p : Strategy M I Y) (i : I) (m : M) (t : List Y) :
    p.run i m = t ↔ matchesRows i m (p.rows t) := by
  induction p generalizing t with
  | stop => cases t <;> simp [run, rows, matchesRows]
  | ask q next ih =>
    cases t with
    | nil => simp [run, rows, matchesRows]
    | cons y ys =>
      rw [run, List.cons.injEq, rows, matches_cons]
      by_cases h : q.answer i m = y
      · simp only [h, ih]
      · simp [h]

end Interaction
end UniformMask.Adaptive
