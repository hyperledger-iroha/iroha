import Fastpq.ButterflyFold
import Fastpq.Geometry
import Fastpq.QueryPaths

/-! Coefficient-polynomial completeness of the q77 query walk. We reconstruct
the ordered interpolation nodes from the initial coset and the integer stride.
Both the next polynomial evaluation and every shared edge then follow from
field identities. Each verifier fold runs the checked radix-two butterfly. -/
-- Rust: crates/fastpq_prover/src/backend.rs::fn point(self, index:
-- Rust: crates/fastpq_prover/src/backend.rs::fn folded(self, arity:
-- Rust: crates/fastpq_prover/src/backend.rs::fn coset_generator(self,
-- Rust: crates/fastpq_prover/src/backend/deep_coefficient_replay.rs::fn fiber(&self,
-- Rust: crates/fastpq_prover/src/backend/deep_coefficient_replay.rs::fn fold_coefficients(
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_coset(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:

namespace Fastpq.QueryPathsAlgebra

open Lean.Grind Fastpq.QueryPaths
open Fastpq.QuerySampler (modulus)
open Sumeragi.Availability.Interpolation (evaluate interpolate)
attribute [local instance] Semiring.natCast
variable {F : Type} [Field F] [IsCharP F modulus]

omit [IsCharP F modulus] in
private theorem powPow (x : F) (m n : Nat) : (x^m)^n = x^(m*n) := by
  induction n with
  | zero => simp [Semiring.pow_zero]
  | succ n ih => rw [Semiring.pow_succ, ih, Nat.mul_succ, Semiring.pow_add]

omit [IsCharP F modulus] in
private theorem pow_ne_zero (x : F) (hx : x ≠ 0) (i : Nat) : x^i ≠ 0 := by
  induction i with
  | zero => simpa [Semiring.pow_zero] using (Ne.symm Field.zero_ne_one : (1:F) ≠ 0)
  | succ i ih =>
    rw [Semiring.pow_succ]
    exact fun h => (Field.of_mul_eq_zero h).elim ih hx

/-- The original coset after a cumulative stride of coefficient folds. -/
def point (stride i : Nat) : F :=
  (Geometry.initialOffset : F)^stride * (Geometry.initialRoot : F)^(stride*i)

private theorem point_ne_zero (s i : Nat) : (point s i : F) ≠ 0 := by
  have root : (Geometry.initialRoot : F) ≠ 0 := fun h => (by decide : Geometry.initialRoot ≠ 0)
    ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide : Geometry.initialRoot < modulus)).mp h)
  have off : (Geometry.initialOffset : F) ≠ 0 := fun h => (by decide : Geometry.initialOffset ≠ 0)
    ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide : Geometry.initialOffset < modulus)).mp h)
  exact fun h => (Field.of_mul_eq_zero h).elim (pow_ne_zero _ off _) (pow_ne_zero _ root _)

/-- The coset generator of a fiber is a power of the certified order-128
terminal generator. All five profile stages satisfy these arithmetic relations. -/
structure Stage where
  stride : Nat
  width : Nat
  arity : Nat
  jump : Nat
  widthPos : 0 < width
  arityPos : 0 < arity
  jumpPos : 0 < jump
  generatorStep : stride * width = 65536 * jump
  period : jump * arity = 128
  radix : Butterfly.Arity
  radixSize : arity = radix.size

def nodes (s : Stage) (g : Nat) : List F :=
  (List.range s.arity).map (fun j => point s.stride (g+s.width*j))

private theorem node_position (s : Stage) (g j : Nat) :
    (point s.stride (g+s.width*j) : F) =
      point s.stride g * (Geometry.generator : F)^(s.jump*j) := by
  have root : (Geometry.initialRoot : F)^65536 = (Geometry.generator : F) :=
    (Geometry.profile_coordinates (F := F)).1
  simp only [point, Nat.mul_add, ← Nat.mul_assoc s.stride s.width j, s.generatorStep,
    Nat.mul_assoc 65536, Semiring.pow_add, ← powPow _ 65536, root, Semiring.mul_assoc]

private theorem nodes_distinct (s : Stage) (g : Nat) : (nodes s g : List F).Nodup := by
  apply List.pairwise_iff_getElem.mpr
  intro i j hi hj lt eq
  simp only [nodes, List.length_map, List.length_range] at hi hj
  simp only [nodes, List.getElem_map, List.getElem_range, node_position] at eq
  have cancel := Field.inv_mul_cancel (point_ne_zero (F := F) s.stride g)
  have genEq : (Geometry.generator : F)^(s.jump*i) = (Geometry.generator : F)^(s.jump*j) := by grind
  have ilt : s.jump*i < 128 := s.period ▸ Nat.mul_lt_mul_of_pos_left hi s.jumpPos
  have jlt : s.jump*j < 128 := s.period ▸ Nat.mul_lt_mul_of_pos_left hj s.jumpPos
  have same := (Geometry.terminalDomain F).distinct _ _ ilt jlt genEq
  exact (Nat.ne_of_lt (Nat.mul_lt_mul_of_pos_left lt s.jumpPos)) same

private theorem nodes_power (s : Stage) (g : Nat) :
    ∀ y ∈ (nodes s g : List F), y^s.arity = point (s.stride*s.arity) g := by
  intro y hy
  obtain ⟨j, _, rfl⟩ := List.mem_map.mp hy
  rw [node_position, CommSemiring.mul_pow, powPow _ (s.jump*j)]
  have reorder : s.jump*j*s.arity = 128*j := by rw [Nat.mul_right_comm, s.period]
  have order : (Geometry.generator : F)^128 = 1 := (Geometry.terminalDomain F).order
  rw [reorder, ← powPow, order, Semiring.one_pow, Semiring.mul_one]
  simp only [point, CommSemiring.mul_pow, powPow, Nat.mul_right_comm s.stride g s.arity]

private def fiberDomain (s : Stage) (g : Nat) : Algebra.Terminal.Domain F where
  n := s.arity
  two_le := by rw [s.radixSize]; cases s.radix <;> decide
  generator := (Geometry.generator : F)^s.jump
  offset := point s.stride g
  offsetNonzero := point_ne_zero _ _
  inverseExists := by
    have bound : s.arity < modulus := by rw [s.radixSize]; cases s.radix <;> decide
    exact fun h => (Nat.ne_of_gt s.arityPos) ((IsCharP.natCast_eq_zero_iff_of_lt modulus bound).mp h)
  order := by rw [powPow, s.period]; exact (Geometry.terminalDomain F).order
  distinct := by
    intro i j hi hj eq
    rw [powPow, powPow] at eq
    have left := s.period ▸ Nat.mul_lt_mul_of_pos_left hi s.jumpPos
    have right := s.period ▸ Nat.mul_lt_mul_of_pos_left hj s.jumpPos
    exact Nat.eq_of_mul_eq_mul_left s.jumpPos
      ((Geometry.terminalDomain F).distinct _ _ left right eq)

private theorem wire_nodes (s : Stage) (g : Nat) :
    Butterfly.cosetNodes (fiberDomain (F := F) s g) = nodes s g := by
  simp only [Butterfly.cosetNodes, fiberDomain, nodes, node_position, powPow]

/-- Fibers are sent in Rust's strided order. After the verifier validates the
length it reads each coordinate in the CPU bit-reversed butterfly. -/
def oracle (s : Stage) (p : List F) (β : F) (auth : Leaves F → Bool) : Oracle F where
  width := s.width
  arity := s.arity
  fold := fun g values =>
    Butterfly.foldCanonical s.radix ((Geometry.generator : F)^s.jump) (point s.stride g) β
      (fun j => values[j]?.getD 0)
  authenticate := auth
  fiber := fun g => (nodes s g).map (fun y => evaluate p y)

/-- On every profile stage the CPU bit-reversed fold of the producer's actual
strided evaluations equals the evaluation at its lower-degree next-layer point. -/
theorem fold_at_group (s : Stage) (p q : List F) (β : F) (auth : Leaves F → Bool)
    (g count : Nat) (produced : Algebra.fold s.arity count β p = some q) :
    (oracle s p β auth).fold g ((oracle s p β auth).fiber g) =
      evaluate q (point (s.stride*s.arity) g) := by
  let d := fiberDomain (F := F) s g
  change Butterfly.foldCanonical s.radix d.generator d.offset β _ = _
  rw [Butterfly.fold_eq_interpolate s.radix d s.radixSize _ (evaluate p) (by
    intro j hj
    change j < s.arity at hj
    simp [d, fiberDomain, oracle, nodes, List.getElem?_range hj, node_position, powPow])]
  rw [show Butterfly.cosetNodes d = nodes s g from wire_nodes s g]
  exact Algebra.fiberAgreesWithProducer _ _ _ _ _ _ _ produced (nodes_distinct s g)
    (by simp [nodes]) (nodes_power s g)

/-- Pointwise correctness of the finite intermediate known list. -/
def Tracks (stride length : Nat) (p : List F) (known : Samples F) : Prop :=
  ∀ e ∈ known, e.1 < length ∧ e.2 = evaluate p (point stride e.1)

/-- The only evidence supplied by the opening backend concerns the actual ordered
Merkle batches that this honest codeword and the sampled queries require. -/
def Authenticates : List (Oracle F) → Samples F → Prop
  | [], _ => True
  | o :: os, known => o.authenticate (leaves (groups o.width known) o.fiber) = true ∧
      Authenticates os (honestNext o known)

private theorem prepend (s : Stage) (p q : List F) (β : F) (auth : Leaves F → Bool)
    (count : Nat) (produced : Algebra.fold s.arity count β p = some q)
    {known : Samples F} {os : List (Oracle F)} {terminal : List F}
    (tracked : Tracks s.stride (s.width*s.arity) p known)
    (valid : Authenticates (oracle s p β auth :: os) known)
    (next : ∀ k, Tracks (s.stride*s.arity) s.width q k → Authenticates os k →
      Consistent terminal os k) : Consistent terminal (oracle s p β auth :: os) known := by
  refine ⟨s.widthPos, s.arityPos, fun _ _ => by simp [oracle, nodes], ?_, valid.1,
    next _ ?_ valid.2⟩
  · intro e he
    have ⟨bound, correct⟩ := tracked e he
    have coord : e.1/s.width < s.arity :=
      (Nat.div_lt_iff_lt_mul s.widthPos).mpr (Nat.mul_comm s.arity s.width ▸ bound)
    simp [oracle, nodes, List.getElem?_range coord, Nat.mod_add_div, correct]
  · intro e he
    obtain ⟨g, hg, rfl⟩ := List.mem_map.mp he
    obtain ⟨k, _, eq⟩ := mem_groups.mp hg
    exact ⟨eq ▸ Nat.mod_lt _ s.widthPos, fold_at_group _ _ _ _ _ _ _ produced⟩

private def s₀ : Stage := ⟨1, 524288, 16, 8, by decide, by decide, by decide, rfl, rfl, .sixteen, rfl⟩
private def s₁ : Stage := ⟨16, 32768, 16, 8, by decide, by decide, by decide, rfl, rfl, .sixteen, rfl⟩
private def s₂ : Stage := ⟨256, 4096, 8, 16, by decide, by decide, by decide, rfl, rfl, .eight, rfl⟩
private def s₃ : Stage := ⟨2048, 512, 8, 16, by decide, by decide, by decide, rfl, rfl, .eight, rfl⟩
private def s₄ : Stage := ⟨16384, 128, 4, 32, by decide, by decide, by decide, rfl, rfl, .four, rfl⟩

/-- Produce the honest codewords and terminal coefficients from one coefficient
list. The five challenges are already bound to the transcript. -/
def coefficientOracles (p : List F) (β₀ β₁ β₂ β₃ β₄ : F) (auth : Nat → Leaves F → Bool) :
    Option (List (Oracle F) × List F) := do
  let a ← Algebra.fold 16 8192 β₀ p
  let b ← Algebra.fold 16 512 β₁ a
  let c ← Algebra.fold 8 64 β₂ b
  let d ← Algebra.fold 8 8 β₃ c
  let q ← Algebra.fold 4 2 β₄ d
  return ([oracle s₀ p β₀ (auth 0), oracle s₁ a β₁ (auth 1), oracle s₂ b β₂ (auth 2),
    oracle s₃ c β₃ (auth 3), oracle s₄ d β₄ (auth 4)], q)

/-- The full terminal passed to both the path and inverse Fourier checks. -/
def terminalVector (q : List F) : List F :=
  (List.range 128).map (fun j => evaluate q (point 65536 j))

private theorem terminal_point (j : Nat) : (point 65536 j : F) =
    (Geometry.offset : F) * (Geometry.generator : F)^j := by
  have ⟨root, off⟩ := Geometry.profile_coordinates (F := F)
  change (Geometry.initialRoot : F)^65536 = _ at root
  change (Geometry.initialOffset : F)^65536 = _ at off
  rw [point, ← powPow, root, off]

private theorem terminal_degree (q : List F) (size : q.length = 2) :
    Algebra.Terminal.accepts (Geometry.terminalDomain F)
      (fun j => ((terminalVector q)[j]?).getD 0) := by
  apply (Geometry.profile_terminal_iff _).mpr
  match q, size with
  | [a,b], _ =>
    refine ⟨a, b, fun j hj => ?_⟩
    simp only [terminalVector, List.getElem?_map, List.getElem?_range hj, Option.map_some,
      Option.getD_some, terminal_point, evaluate]
    grind

variable [DecidableEq F]

/-- For every honest starting polynomial at the exact q77 degree bound, every
five challenges, and every successful query tape, the five producer folds
construct codewords that pass the full terminal test. If the selected honest
Merkle openings authenticate, the verifier accepts the compressed proof and
all merged incoming edges. No intermediate value or per-query fold equation is
supplied as a hypothesis. -/
theorem coefficient_query_completeness (p : List F) (size : p.length = 131072)
    (β₀ β₁ β₂ β₃ β₄ : F) (auth : Nat → Leaves F → Bool)
    {tape qs : List Nat} (decoded : QuerySampler.decode tape = some qs) :
    let atIndex := fun i => evaluate p (point 1 i)
    let initial := qs.map fun i => (i, atIndex i)
    ∃ os q, coefficientOracles p β₀ β₁ β₂ β₃ β₄ auth = some (os, q) ∧
      Algebra.profileFold p β₀ β₁ β₂ β₃ β₄ = some q ∧
      Algebra.Terminal.accepts (Geometry.terminalDomain F)
        (fun j => ((terminalVector q)[j]?).getD 0) ∧
      (Authenticates os initial →
        verifyQ77 tape atIndex (encode os initial) (terminalVector q) = true) := by
  dsimp only
  obtain ⟨a, h₀, la⟩ := Algebra.foldComplete (r := 16) (n := 8192) β₀ (by decide) size
  obtain ⟨b, h₁, lb⟩ := Algebra.foldComplete (r := 16) (n := 512) β₁ (by decide) la
  obtain ⟨c, h₂, lc⟩ := Algebra.foldComplete (r := 8) (n := 64) β₂ (by decide) lb
  obtain ⟨d, h₃, ld⟩ := Algebra.foldComplete (r := 8) (n := 8) β₃ (by decide) lc
  obtain ⟨q, h₄, lq⟩ := Algebra.foldComplete (r := 4) (n := 2) β₄ (by decide) ld
  let os := [oracle s₀ p β₀ (auth 0), oracle s₁ a β₁ (auth 1), oracle s₂ b β₂ (auth 2),
    oracle s₃ c β₃ (auth 3), oracle s₄ d β₄ (auth 4)]
  refine ⟨os, q, by simp [coefficientOracles, os, h₀, h₁, h₂, h₃, h₄],
    by simp [Algebra.profileFold, h₀, h₁, h₂, h₃, h₄], terminal_degree q lq, ?_⟩
  intro openings
  apply q77_honest_completeness decoded (by rfl) (by simp [terminalVector])
  have initial : Tracks 1 QuerySampler.domain p (qs.map fun i => (i, evaluate p (point 1 i))) := by
    intro e he
    obtain ⟨i, hi, rfl⟩ := List.mem_map.mp he
    exact ⟨(QuerySampler.accepted_geometry decoded).2.2 i hi, rfl⟩
  apply prepend s₀ p a β₀ (auth 0) 8192 h₀ initial openings
  intro k hk proof₁
  apply prepend s₁ a b β₁ (auth 1) 512 h₁ hk proof₁
  intro k hk proof₂
  apply prepend s₂ b c β₂ (auth 2) 64 h₂ hk proof₂
  intro k hk proof₃
  apply prepend s₃ c d β₃ (auth 3) 8 h₃ hk proof₃
  intro k hk proof₄
  apply prepend s₄ d q β₄ (auth 4) 2 h₄ hk proof₄
  intro k tracked _ e he
  have ⟨hi, atPoint⟩ := tracked e he
  change e.1 < 128 at hi
  change e.2 = evaluate q (point 65536 e.1) at atPoint
  simp only [terminalVector, List.getElem?_map, List.getElem?_range hi, Option.map_some, atPoint]

end Fastpq.QueryPathsAlgebra
