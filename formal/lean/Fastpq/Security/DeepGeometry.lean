import Fastpq.Security.DeepVerifier

/-! Geometry of q77 under arbitrary committed words. A power map reduces a
point index modulo the next width. The local polynomial of every arity-sized
fiber defines coefficient words before the folding challenge. Its evaluation
after the challenge is exactly the CPU butterfly on the strided openings. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/backend.rs::fn point(self, index:
-- Rust: crates/fastpq_prover/src/backend.rs::fn folded(self, arity:
-- Rust: crates/fastpq_prover/src/backend.rs::fn coset_generator(self,
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_coset(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.DeepGeometry
open Lean.Grind QueryPathsAlgebra OpeningPrivacy
open QuerySampler (modulus)
open Sumeragi.Availability.Interpolation (evaluate recoversAny)
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]

def s₀ : Stage := ⟨1, 524288, 16, 8, by decide, by decide, by decide, rfl, rfl, .sixteen, rfl⟩
def s₁ : Stage := ⟨16, 32768, 16, 8, by decide, by decide, by decide, rfl, rfl, .sixteen, rfl⟩
def s₂ : Stage := ⟨256, 4096, 8, 16, by decide, by decide, by decide, rfl, rfl, .eight, rfl⟩
def s₃ : Stage := ⟨2048, 512, 8, 16, by decide, by decide, by decide, rfl, rfl, .eight, rfl⟩
def s₄ : Stage := ⟨16384, 128, 4, 32, by decide, by decide, by decide, rfl, rfl, .four, rfl⟩

def domain (stride n : Nat) : List K := (List.range n).map (point stride)

omit [IsCharP K modulus] in
theorem length (stride n : Nat) : (domain stride n : List K).length = n := by
  rw [domain,List.length_map,List.length_range]

theorem initial (m : Map B K) : Compiled.points m = domain 1 8388608 := by
  unfold Compiled.points domain
  exact List.map_congr_left (fun i _ => DeepVerifier.position m i)

theorem size (s : Stage) : s.stride * (s.width*s.arity) = 8388608 := by
  rw [← Nat.mul_assoc,s.generatorStep,Nat.mul_assoc,s.period]

theorem next_size (s : Stage) : s.stride*s.arity*s.width = 8388608 := by
  rw [Nat.mul_right_comm,Nat.mul_assoc,size]

/-- A single injectivity proof applies to all six domains. -/
theorem index_eq {stride n i j : Nat} (size : stride*n = 8388608)
    (hi : i < n) (hj : j < n) (eq : (point stride i : K) = point stride j) : i = j := by
  have pos : 0 < stride := by
    by_cases z : stride = 0
    · simp [z] at size
    · omega
  have nz : (Geometry.initialOffset : K) ≠ 0 := fun h =>
    (by decide : Geometry.initialOffset ≠ 0)
      ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide)).mp h)
  have inv := congrArg (fun x : K => x^stride) (Field.inv_mul_cancel nz)
  simp only [CommSemiring.mul_pow,Semiring.one_pow] at inv
  have same := congrArg (fun y => ((Geometry.initialOffset : K)⁻¹)^stride * y) eq
  simp only [point,← Semiring.mul_assoc,inv,Semiring.one_mul] at same
  have eq' := NumeratorDomain.initialRootDistinct _ _
    (size ▸ Nat.mul_lt_mul_of_pos_left hi pos) (size ▸ Nat.mul_lt_mul_of_pos_left hj pos) same
  exact Nat.eq_of_mul_eq_mul_left pos eq'

theorem distinct {stride n : Nat} (size : stride*n = 8388608) :
    (domain stride n : List K).Nodup := by
  rw [domain,List.Nodup,List.pairwise_map]
  apply List.pairwise_iff_getElem.mpr
  intro i j hi hj lt eq
  rw [List.length_range] at hi hj
  simp only [List.getElem_range] at eq
  exact Nat.ne_of_lt lt (index_eq size hi hj eq)

theorem input_distinct (s : Stage) : (domain s.stride (s.width*s.arity) : List K).Nodup :=
  distinct (size s)

theorem output_distinct (s : Stage) : (domain (s.stride*s.arity) s.width : List K).Nodup :=
  distinct (next_size s)

/-- Folding an arbitrary coordinate reduces its index modulo the next
width. This also holds for representatives outside the canonical range. -/
theorem push (s : Stage) (i : Nat) :
    (point s.stride i : K)^s.arity = point (s.stride*s.arity) (i%s.width) := by
  have periodic : (Geometry.initialRoot : K)^(s.stride*s.arity*i) =
      (Geometry.initialRoot : K)^(s.stride*s.arity*(i%s.width)) *
      (Geometry.initialRoot : K)^(8388608*(i/s.width)) := by
    rw [← Semiring.pow_add,← next_size s,Nat.mul_assoc _ s.width,← Nat.mul_add,
      Nat.mod_add_div]
  rw [point,point,CommSemiring.mul_pow,NumeratorDomain.powPow,NumeratorDomain.powPow,
    Nat.mul_right_comm _ i,periodic,← NumeratorDomain.powPow _ 8388608,
    Geometry.initial_domain.1,Semiring.one_pow,Semiring.mul_one]

omit [IsCharP K modulus] in
/-- A bounded index occurs at its quotient coordinate in the strided
fiber named by its remainder. -/
theorem in_nodes (s : Stage) {i : Nat} (hi : i < s.width*s.arity) :
    (point s.stride i : K) ∈ nodes s (i%s.width) := by
  have lt : i/s.width < s.arity :=
    (Nat.div_lt_iff_lt_mul s.widthPos).mpr (Nat.mul_comm s.arity s.width ▸ hi)
  exact List.mem_map.mpr ⟨i/s.width,List.mem_range.mpr lt,by rw [Nat.mod_add_div]⟩

theorem fiber (s : Stage) :
    FiberMap (domain s.stride (s.width*s.arity) : List K)
      (domain (s.stride*s.arity) s.width) s.arity := by
  refine ⟨s.arityPos,by rw [length,length],?_,?_⟩
  · intro x hx
    obtain ⟨i,_,rfl⟩ := List.mem_map.mp hx
    exact List.mem_map.mpr ⟨i%s.width,List.mem_range.mpr (Nat.mod_lt _ s.widthPos),
      (push s i).symm⟩
  · intro y hy
    obtain ⟨g,hg,rfl⟩ := List.mem_map.mp hy
    refine ⟨nodes s g,by simp [nodes],?_⟩
    intro x hx eq
    obtain ⟨i,hi,rfl⟩ := List.mem_map.mp hx
    rw [push] at eq
    have hg' := index_eq (next_size s) (Nat.mod_lt _ s.widthPos) (List.mem_range.mp hg) eq
    rw [← hg']
    exact in_nodes s (List.mem_range.mp hi)

/-- Inverting the output coordinate is needed only at actual next-domain
points. Values elsewhere have no effect on agreement or on sampling. -/
private def index (s : Stage) (x : K) : Nat :=
  if h : ∃ i : Fin s.width, point (s.stride*s.arity) i.val = x then
    (Classical.choose h).val else 0

private theorem index_at (s : Stage) {g : Nat} (hg : g < s.width) :
    index s (point (s.stride*s.arity) g : K) = g := by
  have mem : ∃ i : Fin s.width, point (s.stride*s.arity) i.val =
      (point (s.stride*s.arity) g : K) := ⟨⟨g,hg⟩,rfl⟩
  rw [index,dif_pos mem]
  exact index_eq (next_size s) (Classical.choose mem).isLt hg (Classical.choose_spec mem)

/-- The Fourier coefficients of the actual fiber, computed before beta. -/
def poly (s : Stage) (f : K → K) (g : Nat) :=
  let d := fiberDomain (F := K) s g
  Butterfly.interpolant d (fun j => f (d.offset*d.generator^j))

theorem poly_length (s : Stage) (f : K → K) (g : Nat) :
    (poly s f g).length = s.arity := by
  simp only [poly,Butterfly.interpolant,List.length_map,List.length_range]
  rfl

theorem at_node (s : Stage) (f : K → K) (g : Nat) (y : K) (mem : y ∈ nodes s g) :
    evaluate (poly s f g) y = f y := by
  rw [← wire_nodes] at mem
  obtain ⟨j,hj,rfl⟩ := List.mem_map.mp mem
  exact Butterfly.atNode (fiberDomain s g) _ j (List.mem_range.mp hj)

/-- One word on the next domain for each interpolant coefficient. -/
def words (s : Stage) (f : K → K) : List (K → K) :=
  (List.range s.arity).map fun k x => ((poly s f (index s x))[k]?).getD 0

theorem words_length (s : Stage) (f : K → K) : (words s f).length = s.arity := by
  rw [words,List.length_map,List.length_range]

theorem values_at (s : Stage) (f : K → K) {g : Nat} (hg : g < s.width) :
    values (words s f) (point (s.stride*s.arity) g) = poly s f g := by
  simp only [words,values,List.map_map,Function.comp_def,index_at s hg]
  apply List.ext_getElem (by rw [List.length_map,List.length_range,poly_length])
  intro i _ hi
  simp only [List.getElem_map,List.getElem_range,List.getElem?_eq_getElem hi,Option.getD_some]

theorem restricts (s : Stage) (f : K → K) :
    Restricts (domain s.stride (s.width*s.arity)) s.arity (words s f) f := by
  intro x hx
  obtain ⟨i,hi,rfl⟩ := List.mem_map.mp hx
  rw [push,values_at _ _ (Nat.mod_lt _ s.widthPos)]
  exact at_node s f _ _ (in_nodes s (List.mem_range.mp hi))

/-- The oracle's coefficient argument and authenticator do not enter the
fold routine. This equation holds for every set of field-valued symbols,
including tables that do not come from a low-degree polynomial. -/
theorem fold (s : Stage) (f : K → K) (β : K) {g : Nat} (hg : g < s.width) :
    batch (words s f) β (point (s.stride*s.arity) g) =
      (oracle s [] β (fun _ => true)).fold g ((nodes s g).map f) := by
  let d := fiberDomain (F := K) s g
  have align : Butterfly.cosetNodes d = nodes s g := wire_nodes s g
  let v := fun j : Nat => (((nodes s g).map f)[j]?).getD (0:K)
  have entries (j : Nat) (hj : j < d.n) : f (d.offset*d.generator^j) = v j := by
    simp only [v,← align,Butterfly.cosetNodes,List.getElem?_map,List.getElem?_range hj,
      Option.map_some,Option.getD_some]
  rw [batch,values_at _ _ hg]
  symm
  change Butterfly.foldCanonical s.radix d.generator d.offset β v = _
  rw [Butterfly.fold_eq_interpolate s.radix d s.radixSize v f entries]
  refine recoversAny _ (Butterfly.cosetDistinct d) _ ?_ _ ?_ _
  · rw [poly_length,align,nodes,List.length_map,List.length_range]
    exact Nat.le_refl _
  · intro x hx
    rw [align] at hx
    exact (at_node s f g x hx).symm

end
end Fastpq.Security.DeepGeometry
