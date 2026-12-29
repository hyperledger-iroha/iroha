import TerminalAdaptive
import WeightedWires

/-!
Ideal joint message distribution at a common fixed prefix. The terminal
public data can be selected by the outer transcript. Its private table
can also depend on the outer masks. The sample-space hypothesis is
explicit and does not follow from a commitment to the encoded vector.
-/
namespace Terminal.Joint
open Setup Lean.Grind RankTwo.Transpose.DegreeCount
open scoped Classical

abbrev Outer (E : Type) := Weighted.Bundle E 8 15 53
abbrev Inner (E : Type) := Tape E 19
abbrev Sample (F E : Type) := Outer E × Vec F 92

/-- Public choices made at a fixed prefix. Every terminal function can
    depend on the actual outer transcript, including its padded wires. -/
structure Prefix (E : Type) where
  outer : Weighted.Coins E 8 15
  slots : Outer E → Vec (Slot 20) 92
  weights : Outer E → Table E 20
  coins : Outer E → Coins E 19
  keep : Outer E → Inner E → Prop

/-- Earlier coefficients may depend on every outer wire pad. The table
    can include the entire outer mask bundle and the outer transcript. -/
structure Private (E : Type) where
  coeff : Vec E 53 → Weighted.Strategy E 8 15
  wires : Vec E 15 → Vec E 53
  table : Outer E → Outer E → Table E 20

variable {F E : Type} [Field F] [Field E]
variable (d : Alphabet F) (B : Coordinates F E) (P : Prefix E) (w : Private E)

def cartesian {A C : Type} (a : List A) (c : List C) :=
  a.flatMap (fun x => c.map (fun z => (x,z)))

/-- The conditional experiment uses each joint pad assignment once.
    This requires 346 independent outer base words and 92 fresh inner
    base words, even after fixing the prefix. -/
def UniformAtPrefix (samples : List (Sample F E)) : Prop :=
  ∃ all : List (Outer E), all.Nodup ∧ (∀ a, a ∈ all) ∧
    all.length = q d^346 ∧ samples.Perm (cartesian all (grid d 92))

theorem cartesianSize {A C : Type} (a : List A) (c : List C) :
    (cartesian a c).length = a.length*c.length := by
  unfold cartesian
  induction a with
  | nil => simp
  | cons x a ih =>
    rw [List.flatMap_cons,List.length_append,List.length_map,ih,List.length_cons,
      Nat.succ_mul,Nat.add_comm]

set_option exponentiation.threshold 512 in
omit [Field F] [Field E] in
theorem fresh (samples : List (Sample F E)) (uniform : UniformAtPrefix d samples) :
    samples.length = q d^438 := by
  obtain ⟨a,_,_,size,h⟩ := uniform
  rw [h.length_eq,cartesianSize,size,grid_size,← Nat.pow_add]

def generate (s : Sample F E) : Outer E × Inner E :=
  let m := Weighted.release w.coeff P.outer w.wires s.1
  let f := encoded B.up 20 92 (P.slots m) (w.table m s.1) s.2
  (m,play 19 (P.coins m) f (P.weights m))

def Valid : Prop := ∀ m t, P.keep m t →
  Weighted.guarded 15 (Weighted.points 8 15 P.outer m.1) ∧
  RightInverse (matrix B 19 92 (P.slots m) (P.weights m) (point 19 (P.coins m) t))

noncomputable def count (samples : List (Sample F E)) (m : Outer E) (t : Inner E) :=
  samples.countP (fun s => decide (P.keep m t ∧ generate B P w s = (m,t)))

theorem singleBlock {A C : Type} [BEq A] [LawfulBEq A] (a : List A) (c : List C) (test : A × C → Bool)
    (x : A) (n : Nat) (each : ∀ u,
      c.countP (fun z => test (u,z)) = (if u == x then 1 else 0)*n) :
    (cartesian a c).countP test = a.count x * n := by
  rw [List.count_eq_countP]
  unfold cartesian
  induction a with
  | nil => simp
  | cons u a ih =>
    rw [List.flatMap_cons,List.countP_append,List.countP_map,List.countP_cons,ih,
        Nat.add_mul,Nat.add_comm]
    simp only [Function.comp_def,each]

/-- For each candidate transcript, only its unique outer mask bundle
    contributes. For that bundle the inner path is fixed and its right
    inverse gives exactly p^14 contributing inner assignments. -/
theorem joint (samples : List (Sample F E)) (uniform : UniformAtPrefix d samples)
    (valid : Valid B P) (m : Outer E) (t : Inner E) :
    count B P w samples m t = if P.keep m t then q d^14 else 0 := by
  by_cases h : P.keep m t
  · obtain ⟨a,nd,full,_,perm⟩ := uniform
    obtain ⟨guard,onto⟩ := valid m t h
    let inv := Weighted.invert w.coeff P.outer w.wires m
    let test := fun s => decide (P.keep m t ∧ generate B P w s = (m,t))
    have each (u : Outer E) :
        (grid d 92).countP (fun z => test (u,z)) =
          (if u == inv then 1 else 0)*q d^14 := by
      have eq : Weighted.release w.coeff P.outer w.wires u = m ↔ u = inv :=
        Weighted.fiber w.coeff P.outer w.wires u m guard
      by_cases hu : u = inv
      · have sent := eq.mpr hu
        have same (z : Vec F 92) : test (u,z) = decide (
            play 19 (P.coins m) (encoded B.up 20 92 (P.slots m) (w.table m u) z)
              (P.weights m) = t) := by
          apply Bool.eq_iff_iff.mpr
          simp only [test,generate,h,sent,true_and,decide_eq_true_eq]
          rw [Prod.mk.injEq]
          exact and_iff_right rfl
        rw [if_pos (beq_iff_eq.mpr hu),Nat.one_mul]
        simp only [same]
        exact countPath d B 19 92 (P.slots m) (P.coins m) (w.table m u) (P.weights m)
          t (by decide) onto
      · have ne := mt eq.mp hu
        rw [if_neg (mt beq_iff_eq.mp hu),Nat.zero_mul]
        apply List.countP_eq_zero.mpr
        intro z _ good
        have e := (_root_.of_decide_eq_true good).2
        exact ne (congrArg Prod.fst e)
    rw [if_pos h]
    change samples.countP test = _
    rw [perm.countP_eq test,singleBlock _ _ test inv _ each,nd.count,if_pos (full _),
      Nat.one_mul]
  · simp [count,h]

theorem independent (samples other : List (Sample F E))
    (a : UniformAtPrefix d samples) (b : UniformAtPrefix d other)
    (valid : Valid B P) (w' : Private E) (m : Outer E) (t : Inner E) :
    count B P w samples m t = count B P w' other m t := by
  rw [joint d B P w samples a valid m t,joint d B P w' other b valid m t]

theorem dimensions :
    2*(8*15+53) = 346 ∧ 346+92 = 438 ∧ 346+78 = 424 ∧ 438-424 = 14 := by decide

#print axioms cartesianSize
#print axioms fresh
#print axioms singleBlock
#print axioms joint
#print axioms independent
#print axioms dimensions
end Terminal.Joint
