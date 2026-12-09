import Fastpq.OpeningView
import Fastpq.CompositionEvaluation

/-! Joint masking of the q77 algebraic answers for fixed public inputs and fixed verifier coins.
The witness chooses its own quotient after the trace pad and its own DEEP polynomial after
the quotient pad. The order of these dependencies is needed for an invertible change of coins. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_fri_rounds(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.FixedView
open Lean.Grind Fastpq.OpeningPrivacy Fastpq.OpeningView Fastpq.QuerySampler
attribute [local instance] Semiring.natCast

variable {B : Type u} {K : Type v} [Field B] [Field K]
abbrev QuotientPad (K : Type v) := Fin 78 → K
abbrev CompositionPad (K : Type v) := Fin 131072 → K

structure Coins (B : Type u) (K : Type v) where
  trace : Pads B
  quotient : QuotientPad K
  composition : CompositionPad K

/-- Each additive shift is determined before sampling the pad it shifts. -/
structure Translation (B : Type u) (K : Type v) where
  trace : Pads B
  quotient : Pads B → QuotientPad K
  composition : Pads B → QuotientPad K → CompositionPad K

def Translation.forward (s : Translation B K) (c : Coins B K) : Coins B K :=
  ⟨fun j i => c.trace j i + s.trace j i,
   fun i => c.quotient i + s.quotient c.trace i,
   fun i => c.composition i + s.composition c.trace c.quotient i⟩

def Translation.backward (s : Translation B K) (c : Coins B K) : Coins B K :=
  let trace := fun j i => c.trace j i - s.trace j i
  let quotient := fun i => c.quotient i - s.quotient trace i
  ⟨trace, quotient, fun i => c.composition i - s.composition trace quotient i⟩

private theorem addSub (a b : K) : a+b-b=a := by grind
private theorem subAdd (a b : K) : a-b+b=a := by grind

/-- The shifts jointly permute the complete finite pad space. The inverse recovers
each earlier pad before subtracting the dependent shift of the next pad. -/
theorem Translation.inverse_laws (s : Translation B K) (c : Coins B K) :
    s.backward (s.forward c) = c ∧ s.forward (s.backward c) = c := by
  cases c
  simp [Translation.forward, Translation.backward, addSub, subAdd]

/-- On a finite space with independent uniform pads, each complete coin tuple has
the same mass. Every observation event occurs equally often for the two coupled
sources, in any enumeration of those tuples without repetitions. -/
theorem Translation.uniform_counts {View : Type w} (s : Translation B K)
    (left right : Coins B K → View) (matched : ∀ c, right (s.forward c) = left c)
    (coins : List (Coins B K)) (unique : coins.Nodup) (all : ∀ c, c ∈ coins)
    (event : View → Bool) :
    coins.countP (event ∘ left) = coins.countP (event ∘ right) := by
  classical
  have inject : ∀ a b, s.forward a = s.forward b → a = b := by
    intro a b eq
    exact (s.inverse_laws a).1.symm.trans ((congrArg s.backward eq).trans (s.inverse_laws b).1)
  have nodup : (coins.map s.forward).Nodup :=
    List.Pairwise.map s.forward (fun a b ne eq => ne (inject a b eq)) unique
  have perm : (coins.map s.forward).Perm coins := by
    apply List.perm_iff_count.mpr
    intro c
    have occurs : c ∈ coins.map s.forward :=
      List.mem_map.mpr ⟨s.backward c, all _, (s.inverse_laws c).2⟩
    simp [nodup.count, unique.count, occurs, all c]
  have event_eq : (event ∘ right) ∘ s.forward = event ∘ left :=
    funext fun c => congrArg event (matched c)
  simpa only [List.countP_map, event_eq] using perm.countP_eq (event ∘ right)

/-- Prover data at the point where each pad is sampled. The high and low
quotients here precede their independent 78-coefficient mask. The DEEP
coefficients already include the outer batching factor λ and exclude the independent pad. -/
structure Source (B : Type u) (K : Type v) where
  witness : Columns B
  quotient : Pads B → K → K × K
  deep : Pads B → QuotientPad K → CompositionPad K

structure OodAnswers (K : Type v) where
  current : Fin 301 → K
  next : Fin 301 → K
  quotient : K × K

structure QueryAnswers (K : Type v) where
  current : Fin 301 → K
  quotient : K × K
  mask : K

omit [Field K] in
private theorem query_eq {a b : QueryAnswers K} (row : a.current = b.current)
    (q : a.quotient = b.quotient) (mask : a.mask = b.mask) : a = b := by
  cases a
  cases b
  simp_all

structure Answers (K : Type v) (Fri : Type w) where
  ood : OodAnswers K
  queries : List (QueryAnswers K)
  fri : Fri

def Source.ood (m : Map B K) (w : Source B K) (r : Pads B) (t : QuotientPad K) (z zNext : K) :
    OodAnswers K :=
  ⟨row m w.witness r z, row m w.witness r zNext, chunks (w.quotient r) t z⟩

def Source.query (m : Map B K) (w : Source B K) (c : Coins B K) (x : K) : QueryAnswers K :=
  ⟨row m w.witness c.trace x, chunks (w.quotient c.trace) c.quotient x,
   padEval identityMap c.composition x⟩

/-- The final argument observes the folded fibers and full terminal for fixed folding
challenges. Merkle hashes, authentication frontiers and Fiat–Shamir challenges have a
separate hiding obligation. -/
def Source.answers {Fri : Type w} (m : Map B K) (w : Source B K) (c : Coins B K)
    (baseQueries : List K) (z zNext : K) (fri : CompositionPad K → Fri) : Answers K Fri :=
  ⟨w.ood m c.trace c.quotient z zNext, baseQueries.map (w.query m c),
    fri (fun i => c.composition i + w.deep c.trace c.quotient i)⟩


abbrev Air (K : Type v) := K → (Fin 301 → K) → (Fin 301 → K) → K
abbrev Relation (K : Type v) := K → (Fin 301 → K) → K × K → OodAnswers K → K

/-- The two algebraic producer obligations for this fixed view. The unmasked
quotient reconstructs the shared AIR; the DEEP coefficients evaluate to the
shared batching expression applied to that prover's own openings. -/
structure Source.Honest (m : Map B K) (w : Source B K) (baseQueries : List K)
    (rotation z : K) (air : Air K) (relation : Relation K) : Prop where
  quotient : ∀ r x, x ∈ z :: baseQueries →
    (x^65536-1) * ((w.quotient r x).1 + x^65536*(w.quotient r x).2) =
      air x (row m w.witness r x) (row m w.witness r (rotation*x))
  deep : ∀ r t x, x ∈ baseQueries →
    padEval identityMap (w.deep r t) x = relation x (row m w.witness r x)
      (chunks (w.quotient r) t x) (w.ood m r t z (rotation*z))

/-- Under the two producer identities, one bijection of the independent pads
gives identical fixed-coin algebraic answers. It simultaneously preserves both OOD
rows, the OOD quotient, every query row, quotient and independent-mask opening,
and all deterministic FRI disclosures. -/
theorem fixedAnswersCoupling [IsCharP B modulus] (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : decode tape = some indices)
    (z : K) (ood : ¬ ∃ b, m.apply b = z) (a b : Source B K)
    (air : Air K) (relation : Relation K) :
    let nodes := indices.map fun i => m.apply (queryPoint i)
    let ω : B := (Geometry.initialRoot : B)^128
    a.Honest m nodes (m.apply ω) z air relation →
    b.Honest m nodes (m.apply ω) z air relation →
    ∃ s : Translation B K, ∀ c : Coins B K,
      s.backward (s.forward c) = c ∧ s.forward (s.backward c) = c ∧
      ∀ {Fri : Type w} (fri : CompositionPad K → Fri),
        b.answers m (s.forward c) nodes z (m.apply ω*z) fri =
          a.answers m c nodes z (m.apply ω*z) fri := by
  classical
  intro nodes ω ha hb
  obtain ⟨tr, tracePaired⟩ := jointOpeningCoupling m σ frobenius fixed period decoded z ood
    a.witness b.witness air
  let shiftR := fun (r : Pads B) (j : Fin 301) (i : Fin 162) => r j i + tr j i
  have pair (r : Pads B) := (tracePaired r).2 (a.quotient r) (b.quotient (shiftR r))
    (ha.quotient r) (hb.quotient (shiftR r))
  let qt := fun r => Classical.choose (pair r)
  let shiftT := fun (r : Pads B) (t : QuotientPad K) (i : Fin 78) => t i + qt r i
  have sameQ (r : Pads B) (t : QuotientPad K) (x : K) (hx : x ∈ z :: nodes) :
      chunks (b.quotient (shiftR r)) (shiftT r t) x = chunks (a.quotient r) t x :=
    Classical.choose_spec (pair r) t x hx
  have sameRows (r : Pads B) (x : K) (hx : x ∈ z :: nodes) :
      row m b.witness (shiftR r) x = row m a.witness r x ∧
      row m b.witness (shiftR r) (m.apply ω*x) = row m a.witness r (m.apply ω*x) := by
    obtain ⟨current, next⟩ := currentAndNext m σ indices ω z x hx
    exact ⟨(tracePaired r).1 x current, (tracePaired r).1 _ next⟩
  have sameOod (r : Pads B) (t : QuotientPad K) :
      b.ood m (shiftR r) (shiftT r t) z (m.apply ω*z) = a.ood m r t z (m.apply ω*z) := by
    have rows := sameRows r z (.head _)
    rw [Source.ood, Source.ood, rows.1, rows.2, sameQ r t z (.head _)]
  have agreement (r : Pads B) (t : QuotientPad K) (x : K) (hx : x ∈ nodes) :
      padEval identityMap (a.deep r t) x =
        padEval identityMap (b.deep (shiftR r) (shiftT r t)) x := by
    have member := List.Mem.tail z hx
    rw [ha.deep r t x hx, hb.deep _ _ x hx, (sameRows r x member).1, sameQ r t x member, sameOod]
  have pairedDeep (r : Pads B) (t : QuotientPad K) :=
    compositionCoupling id (a.deep r t) (b.deep (shiftR r) (shiftT r t)) nodes (agreement r t)
  let s : Translation B K := ⟨tr, qt, fun r t => Classical.choose (pairedDeep r t)⟩
  refine ⟨s, fun c => ⟨(s.inverse_laws c).1, (s.inverse_laws c).2, ?_⟩⟩
  intro Fri fri
  have mask := Classical.choose_spec (pairedDeep c.trace c.quotient) c.composition
  unfold Source.answers
  congr 1
  · exact sameOod _ _
  · apply List.map_congr_left
    intro x hx
    have member := List.Mem.tail z hx
    apply query_eq
    · exact (sameRows c.trace x member).1
    · exact sameQ c.trace c.quotient x member
    · dsimp only [Source.query, Translation.forward, s]
      exact mask.2.2 x hx
  · exact congrArg fri mask.1

end Fastpq.FixedView
