import Fastpq.Security.GoldilocksTower
import Fastpq.Security.Verifier

/-! The challenge decoder enumerates exactly the concrete field. Connect the
verified CPU operations to this same representation and construct the verifier
profile with no field, basis, root or cardinality hypothesis. -/

-- Rust: crates/fastpq_prover/src/field.rs::fn add_base(left:
-- Rust: crates/fastpq_prover/src/field.rs::fn sub_base(left:
-- Rust: crates/fastpq_prover/src/field.rs::fn mul_base(left:
-- Rust: crates/fastpq_prover/src/field.rs::fn add(self, other:
-- Rust: crates/fastpq_prover/src/field.rs::fn sub(self, other:
-- Rust: crates/fastpq_prover/src/field.rs::fn mul_base(self, scalar:
-- Rust: crates/fastpq_prover/src/field.rs::fn mul(self, other:
-- Rust: crates/fastpq_prover/src/backend/polynomial_field.rs::impl PolynomialField for GoldilocksFp4V1
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.FieldRealization
open Lean.Grind
open Fastpq.QuerySampler (modulus)
open Fastpq.FieldExtension (Coefficients evaluate)
attribute [local instance] Semiring.natCast
noncomputable section

/-- The two objects in this equation are the four unmodified u64 registers
and their unique field value. The order is c₀,c₁,c₂,c₃. -/
theorem cpu_mul (a b : Coefficients (BitVec 64)) :
    FieldExtension.mul a b =
      limbs (evaluate (a.map BitVec.toNat) g * evaluate (b.map BitVec.toNat) g) := by
  rw [← FieldExtension.mul_evaluate a b g root]
  refine (decode_limbs _ ?_).symm
  rw [FieldExtension.mul_correct]
  exact ⟨Nat.mod_lt _ (by decide),Nat.mod_lt _ (by decide),
    Nat.mod_lt _ (by decide),Nat.mod_lt _ (by decide)⟩

/-- CPU inversion agrees with field inversion, including refusal of zero
and noncanonical operands. -/
theorem cpu_inverse (a : Coefficients Nat) :
    FieldInverse.inverse a =
      if FieldInverse.Canonical a ∧ a ≠ FieldInverse.zero
      then some (limbs (evaluate a g)⁻¹) else none := by
  split
  next valid =>
    obtain ⟨b,ok,canon,_,left⟩ := FieldBasis.inverse_at_root a g root valid.1 valid.2
    have eq := Field.eq_inv_of_mul_eq_one left
    rw [← eq,decode_limbs b canon,ok]
  next invalid =>
    cases h : FieldInverse.inverse a with
    | none => rfl
    | some b =>
      obtain ⟨canon,nonzero,_⟩ := FieldInverse.inverse_sound a b g root h
      exact False.elim (invalid ⟨canon,nonzero⟩)

theorem cpu_base (x y : BitVec 64) :
    Fastpq.Field.addBase x y = repr ((x.toNat:Base) + (y.toNat:Base)) ∧
    Fastpq.Field.subBase x y = repr ((x.toNat:Base) - (y.toNat:Base)) ∧
    Fastpq.Field.mulBase x y = repr ((x.toNat:Base) * (y.toNat:Base)) := by
  rw [Fastpq.Field.add_base_correct, Fastpq.Field.mul_base_correct,
    Fastpq.Field.sub_base_correct, ← Semiring.natCast_mul, ← Semiring.natCast_add]
  refine ⟨rfl,?_,rfl⟩
  change _ = ((modulus - y.toNat % modulus) + (x.toNat % modulus)) % modulus
  have lt : y.toNat % modulus < modulus := Nat.mod_lt _ (by decide)
  exact congrArg (· % modulus) (by omega)

/-- The extension add/sub methods call the scalar routine at each index. -/
def pairwise (op : BitVec 64 → BitVec 64 → Nat)
    (a b : Coefficients (BitVec 64)) : Coefficients Nat :=
  ⟨op a.c0 b.c0, op a.c1 b.c1, op a.c2 b.c2, op a.c3 b.c3⟩

theorem cpu_add (a b : Coefficients (BitVec 64)) :
    pairwise Fastpq.Field.addBase a b =
      limbs (evaluate (a.map BitVec.toNat) g + evaluate (b.map BitVec.toNat) g) := by
  simp only [pairwise,Coefficients.map,coordinates,limbs,Adj.add_x,Adj.add_y,
    (cpu_base _ _).1]

theorem cpu_sub (a b : Coefficients (BitVec 64)) :
    pairwise Fastpq.Field.subBase a b =
      limbs (evaluate (a.map BitVec.toNat) g - evaluate (b.map BitVec.toNat) g) := by
  simp only [pairwise,Coefficients.map,coordinates,(cpu_base _ _).2.1,limbs,
    Ring.sub_eq_add_neg,Adj.add_x,Adj.add_y,Adj.neg_x,Adj.neg_y]

theorem cpu_scale (a : Coefficients (BitVec 64)) (k : BitVec 64) :
    a.map (fun x => Fastpq.Field.mulBase x k) =
      limbs (evaluate (a.map BitVec.toNat) g * embedding.apply k.toNat) := by
  simp only [Coefficients.map,coordinates,limbs,embedding,Adj.mul_x,Adj.mul_y,
    Semiring.mul_zero,Semiring.add_zero,AddCommMonoid.zero_add,
    (cpu_base _ _).2.2]

private theorem prepend_word {x n : Nat} {l : List Nat}
    (small : x < modulus) (tail : l ∈ Sampling.tapes (List.range Game.p) n) :
    x::l ∈ Sampling.tapes (List.range Game.p) (n+1) := by
  rw [Sampling.tapes]
  exact List.mem_flatMap.mpr ⟨x,List.mem_range.mpr small,List.mem_map.mpr ⟨l,tail,rfl⟩⟩

theorem all_points (t : Extension) : t ∈ Tapes.canonical 4 (Tapes.fp4 g) := by
  let a := limbs t
  obtain ⟨h₀,h₁,h₂,h₃⟩ := limbs_canonical t
  have nil : [] ∈ Sampling.tapes (List.range Game.p) 0 := .head _
  have h := prepend_word h₀ (prepend_word h₁ (prepend_word h₂ (prepend_word h₃ nil)))
  exact List.mem_filterMap.mpr ⟨[a.c0,a.c1,a.c2,a.c3],h,congrArg some (encode_limbs t)⟩

theorem distinct : (Tapes.canonical 4 (Tapes.fp4 g)).Nodup :=
  Tapes.scalar_distinct (Tapes.fp4_encoding _ root)

private noncomputable def pack (l : List Extension) (nd : l.Nodup) (full : ∀ t, t ∈ l)
    (count : l.length = modulus^4) : { s : FieldSizes Base Extension // s.extension.Nodup } :=
  ⟨{
    base := baseList
    extension := l
    distinct := distinct_base
    allBase := full_base
    allExtension := full
    baseCount := by rw [baseList,List.length_map,List.length_range]
    quartic := by rw [baseList,List.length_map,List.length_range,count]
   },nd⟩

private noncomputable def space : { s : FieldSizes Base Extension // s.extension.Nodup } :=
  pack (Tapes.canonical 4 (Tapes.fp4 g)) distinct all_points (Tapes.canonical_size _ _)

noncomputable def sizes : FieldSizes Base Extension := space.val

theorem sizes_distinct : sizes.extension.Nodup := space.property

theorem period (t : Extension) :
    let f := (Goldilocks.sigma embedding sizes).apply
    f (f (f (f t))) = t :=
  Goldilocks.period embedding sizes sizes_distinct t

noncomputable def profile (agreement : Agreement.Correlated (Tapes.canonical 4 (Tapes.fp4 g))) :
    Verifier.Profile Base Extension :=
  ⟨embedding,sizes,g,root,agreement⟩

end
end Fastpq.Security.FieldRealization
