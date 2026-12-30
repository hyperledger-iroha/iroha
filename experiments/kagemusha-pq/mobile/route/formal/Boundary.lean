import Packed
import View

/-!
Joint message count for two evaluations given eight additional independent
base pads. All inputs to the evaluation map must be settled before these
eight words in the conditional sample space. No hash outputs are modelled.
-/
namespace Route.Boundary
open Terminal Terminal.Joint Setup Lean.Grind RankTwo.Transpose.DegreeCount
open scoped Classical
variable {F E : Type} [Field F] [Field E]

abbrev Readout (E : Type) := (E × E) × (E × E)
abbrev Pair (F : Type) := Gap.Basis.Pad F × Gap.Basis.Pad F

def unpack : Vec F 8 → Pair F
  | (a,b,c,d,e,f,g,h,_) => (((a,b),(c,d)),((e,f),(g,h)))

def pack : Pair F → Vec F 8
  | (((a,b),(c,d)),((e,f),(g,h))) => (a,b,c,d,e,f,g,h,PUnit.unit)

omit [Field F] in
theorem unpack_pack (x : Pair F) : unpack (pack x) = x := rfl
omit [Field F] in
theorem pack_unpack (x : Vec F 8) : pack (unpack x) = x := rfl

/-- One two-point check, including its nonzero weight requirements. -/
structure Instance (F E : Type) [Field F] [Field E] where
  basis : Gap.Basis F E
  points : Gap.Basis.Test basis
  data : Nat → E
  weights : Nat → E
  left : Gap.ev (Gap.weights weights (2^20)) (basis.point points.u) ≠ 0
  right : Gap.ev (Gap.weights weights (2^20)) (basis.point points.v) ≠ 0

def evaluate (i : Instance F E) (p : Vec F 8) : Readout E :=
  i.points.view (2^20) i.data i.weights (unpack p)

def inverse (i : Instance F E) (z : Readout E) :=
  pack (i.points.unview (2^20) i.data i.weights z)

theorem exact_read (i : Instance F E) (p : Vec F 8) (z : Readout E) :
    evaluate i p = z ↔ p = inverse i z := by
  constructor
  · intro h
    rw [←h]
    unfold inverse evaluate
    rw [Gap.Basis.Test.unview_view _ _ _ _ i.left i.right,pack_unpack]
  · rintro rfl
    unfold evaluate inverse
    rw [unpack_pack, Gap.Basis.Test.view_unview _ _ _ _ i.left i.right]

variable (d : Alphabet F)
theorem once (i : Instance F E) (z : Readout E) :
    (grid d 8).countP (fun p => decide (evaluate i p = z)) = 1 := by
  have h : (fun p => decide (evaluate i p = z)) = (fun p => p == inverse i z) := by
    funext p
    apply Bool.eq_iff_iff.mpr
    rw [decide_eq_true_eq,beq_iff_eq,exact_read]
  rw [h,← List.count_eq_countP]
  rw [(grid_once d 8).count,if_pos (grid_all d 8 _)]

/-- Data, weights and admissible challenges may depend on every earlier
    pad and message. The fresh pad vector always ranges over its full grid. -/
theorem extend {A : Type} (xs : List A) (keep : A → Prop)
    (i : A → Instance F E) (z : Readout E) :
    (cartesian xs (grid d 8)).countP (fun s =>
      decide (keep s.1 ∧ evaluate (i s.1) s.2 = z)) =
      xs.countP (fun a => decide (keep a)) := by
  unfold cartesian
  induction xs with
  | nil => simp
  | cons a xs ih =>
    rw [List.flatMap_cons,List.countP_append,List.countP_map,List.countP_cons,ih]
    by_cases ok : keep a
    · simp only [Function.comp_def,ok,true_and,decide_true,if_true,once]
      rw [Nat.add_comm]
    · simp [Function.comp_def,ok]

variable (B : Coordinates F E) (P : Prefix E) (w : Private E)

noncomputable def jointCount (samples : List (Sample F E))
    (i : Sample F E → Instance F E) (v : Packed.Visible E) (t : Inner E) (z : Readout E) :=
  (cartesian samples (grid d 8)).countP (fun s =>
    let r := generate B P w s.1
    decide ((P.keep r.1 r.2 ∧ Packed.visible r.1 = v ∧ r.2 = t) ∧ evaluate (i s.1) s.2 = z))

theorem same (samples : List (Sample F E)) (i : Sample F E → Instance F E)
    (v : Packed.Visible E) (t : Inner E) (z : Readout E) :
    jointCount d B P w samples i v t z = Packed.released B P w samples v t := by
  have h := extend d samples (fun s =>
    let r := generate B P w s
    P.keep r.1 r.2 ∧ Packed.visible r.1 = v ∧ r.2 = t) i z
  unfold jointCount Packed.released
  refine Eq.trans ?_ (Eq.trans h ?_)
  all_goals
    apply congrArg (fun f => List.countP f _)
    funext s
    apply Bool.eq_iff_iff.mpr
    simp only [decide_eq_true_eq]

set_option exponentiation.threshold 512 in
omit [Field F] [Field E] in
theorem total (samples : List (Sample F E)) (a : UniformAtPrefix d samples) :
    (cartesian samples (grid d 8)).length = q d ^ 446 := by
  rw [cartesianSize,fresh d samples a,grid_size,← Nat.pow_add]

theorem joint_size (samples : List (Sample F E)) (i : Sample F E → Instance F E)
    (v : Packed.Visible E) (t : Inner E) (z : Readout E)
    (a : UniformAtPrefix d samples) (ok : Valid B P)
    (all : ∀ x, P.keep (Packed.latent v x) t) (alphabet : Alphabet E)
    (quadratic : q alphabet = q d ^ 2) :
    jointCount d B P w samples i v t z = q d ^ 30 := by
  rw [same]
  exact Packed.cardinality d B P w samples v t a ok all alphabet quadratic

end Route.Boundary
#print axioms Route.Boundary.unpack_pack
#print axioms Route.Boundary.pack_unpack
#print axioms Route.Boundary.exact_read
#print axioms Route.Boundary.once
#print axioms Route.Boundary.extend
#print axioms Route.Boundary.same
#print axioms Route.Boundary.total
#print axioms Route.Boundary.joint_size
