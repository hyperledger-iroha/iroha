import Fastpq.Security.Prior
import Fastpq.Security.PrivacyFold

/-! Fresh-address cases in Appendix C.5. The branch supplies a uniform source
law, the event measured under that law and the coordinate fixed by the address.
The event can enforce additional conditions such as reaching the batch. The
cardinality estimate is a consequence of these data, never a case field. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn chain(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_fri_layers<
-- Rust: crates/fastpq_prover/src/backend/deep_coefficient_replay.rs::fn fold_coefficients(

namespace Fastpq.Security.Sources
open Std Lean.Grind Fastpq.OpeningPrivacy Fastpq.OpeningView Fastpq.FixedView Hybrid
attribute [local instance] Semiring.natCast

variable {R B K X : Type} [CommRing R] [LE R]

/-- A finite uniform source. The measured event here is the actual hit, which
may be a strict subset of the event that its specified field value matches. -/
structure Uniform (X : Type) (x : R) where
  law : Law R X
  unique : law.atoms.Nodup
  equalWeight : ∀ i ∈ law.atoms, (law.atoms.length : R) * law.w i = 1
  hit : X → Bool
  event : x = law.avg (fun i => mark R (hit i))

/-- Turn equal atom weights into exact event counts in the scalar ring. -/
theorem Uniform.eventCount {x : R} (d : Uniform X x) :
    (d.law.atoms.length : R) * x = (d.law.atoms.countP d.hit : R) := by
  refine (congrArg (fun t => (d.law.atoms.length:R) * t) d.event).trans ?_
  dsimp only
  rw [Law.avg, ← total_mul]
  have result (xs : List X) (sub : xs ⊆ d.law.atoms) :
      total xs (fun i => (d.law.atoms.length:R) * (d.law.w i * mark R (d.hit i))) =
        (xs.countP d.hit : R) := by
    induction xs with
    | nil => simp [total, Semiring.natCast_zero]
    | cons i xs ih =>
      rw [total, ← Semiring.mul_assoc, d.equalWeight i (sub (.head _)), Semiring.one_mul,
        ih (fun _ h => sub (.tail _ h)), List.countP_cons]
      cases d.hit i <;> simp only [mark, Bool.false_eq_true, if_false, if_true,
        Semiring.natCast_add, Semiring.natCast_zero, Semiring.natCast_one] <;> grind
  exact result _ (fun _ h => h)

/-- The trace case covers both an LDE row and the vector of current openings
inside the OOD frame. A joined address fixes one independent mask evaluation.
A FRI address fixes an evaluation at a specified stage and position. -/
inductive Case (B K : Type) [Field B] [Field K] (x : R) : Type 1 where
  | empty (unreached : x = 0)
  | label {Y : Type} (d : Uniform Y x) (large : 2^256 ≤ d.law.atoms.length)
      (target : Y) (fixes : ∀ a ∈ d.law.atoms, d.hit a → a = target)
  | trace (m : Map B K) (sizes : FieldSizes B K) (cols : Columns B)
      (point : K) (off : point^65536 - 1 ≠ 0) (d : Uniform (Pads B) x)
      (full : ∀ r, r ∈ d.law.atoms) (target : Fin 301 → K)
      (fixes : ∀ r, d.hit r → row m cols r point = target)
  | joined (sizes : FieldSizes B K) (distinct : sizes.extension.Nodup)
      (point : K) (d : Uniform (CompositionPad K) x)
      (full : ∀ r, r ∈ d.law.atoms) (target : K)
      (fixes : ∀ r, d.hit r → padEval identityMap r point = target)
  | fri (sizes : FieldSizes B K) (distinct : sizes.extension.Nodup)
      (d : Uniform (CompositionPad K) x) (full : ∀ r, r ∈ d.law.atoms)
      (offset : CompositionPad K) (challenges : Fin 5 → K) (stage : Fin 6)
      (point target : K)
      (fixes : ∀ r, d.hit r → friCoordinate (List.ofFn (fun j => r j + offset j))
        challenges stage point = some target)

variable [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

private theorem positive {x : R} (d : Uniform X x) : 0 < d.law.atoms.length := by
  have nonempty : d.law.atoms ≠ [] := by
    intro nil
    have norm := d.law.normalized
    rw [nil, total] at norm
    exact (Std.ne_of_lt OrderedRing.zero_lt_one) norm
  exact List.length_pos_iff.mpr nonempty

variable [Field B] [Field K]

/-- For each of the five address cases, supply the count required by the
prior-query comparison. Neither a hit-count bound nor a probability ceiling
is among the inputs. -/
def Case.count {x : R} (w : Case B K x) : Prior.Count x := by
  cases w with
  | empty eq =>
    exact ⟨1,0,by decide, by rw [eq, Semiring.mul_zero, Semiring.natCast_zero]; exact le_refl _, by simp⟩
  | label d large target fixes =>
    exact ⟨_,_,positive d, le_of_eq d.eventCount,
      Prior.label _ d.unique large d.hit (fun a ha b hb wa wb =>
        (fixes a ha wa).trans (fixes b hb wb).symm)⟩
  | trace m sizes cols point off d full target fixes =>
    have h := Prior.trace m sizes cols point off _ d.unique full d.hit target fixes
    rw [sizes.quartic, sizes.baseCount] at h
    exact ⟨_,_,positive d, le_of_eq d.eventCount,h⟩
  | joined sizes distinct point d full target fixes =>
    have h := Prior.joined sizes distinct point _ d.unique full d.hit target fixes
    rw [sizes.quartic, sizes.baseCount] at h
    exact ⟨_,_,positive d, le_of_eq d.eventCount,h⟩
  | fri sizes distinct d full offset challenges stage point target fixes =>
    exact ⟨_,_,positive d, le_of_eq d.eventCount,
      friPreAddress sizes distinct _ d.unique full offset challenges stage point target d.hit fixes⟩

/-- Conditioning on the other coins of the attempt can have any finite law.
The selected source, target point and fixed challenges can vary by branch. -/
structure Mixture (B K : Type) [Field B] [Field K] (x : R) where
  Index : Type
  outer : Law R Index
  score : Index → R
  split : x = outer.avg score
  fresh : ∀ i, Case B K (score i)

/-- A single uniform source when no outer conditioning is needed. -/
def Mixture.single {x : R} (w : Case B K x) : Mixture B K x :=
  let law : Law R Unit := ⟨[()], fun _ => 1, fun _ => le_of_lt OrderedRing.zero_lt_one,
    by simp only [total, Semiring.add_zero]⟩
  ⟨Unit, law, fun _ => x, (law.const x).symm, fun _ => w⟩

theorem preAddress (e : HybridExample.Embedding R) {x : R} (w : Mixture B K x) :
    x ≤ e.f HybridExample.rho := by
  rw [w.split]
  exact le_trans (w.outer.mono (g := fun _ => e.f HybridExample.rho)
    (fun i => Prior.preAddress e (w.fresh i).count)) (le_of_eq (w.outer.const _))

/-- Install the bound obtained from the typed fresh sources while preserving
the exact branch distribution, address edits and both endpoint laws. -/
def certify (e : HybridExample.Embedding R) (c : Comparison R)
    (sources : ∀ y a, Mixture B K ((c.edit y).d.avg fun b => mark R ((c.edit y).hit b a))) :
    Comparison R where
  branches := c.branches
  Branch := c.Branch
  edit := c.edit
  envelope := fun _ => e.f HybridExample.rho
  rare := fun y => ⟨by
    have he := e.le (show 0 ≤ HybridExample.rho by decide +kernel)
    have zero : e.f 0 = 0 := by simpa only [Semiring.natCast_zero] using e.natural 0
    rwa [zero] at he, fun a => preAddress e (sources y a)⟩

end Fastpq.Security.Sources
