import Fastpq.Security.RawReply

/-! Fresh sources for the pre-disclosure comparison. A target specifies
what an address fixes. The remaining bits of the address, or a failure
to reach the batch, can only remove matches. The inner sample is drawn
uniformly after conditioning on all other recorded randomness. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_fri_layers<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(

namespace Fastpq.Security.RawTargets
open Std Lean.Grind OpeningPrivacy OpeningView FixedView Hybrid RawExperiment
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical

/-- A guess made before the fresh sample. Every label, point, offset and
challenge below may depend on earlier history. None uses the fresh draw. -/
inductive Target (B K : Type) [Field B] [Field K] : (C : Type) → List C → Type 1 where
  | absent {C : Type} {xs : List C} : Target B K C xs
  | label {C : Type} {xs : List C} (large : 2^256 ≤ xs.length) (value : C) : Target B K C xs
  | trace {xs : List (Pads B)} (full : ∀ r, r ∈ xs) (cols : Columns B)
      (x : K) (off : x^65536 - 1 ≠ 0) (value : Fin 301 → K) :
      Target B K (Pads B) xs
  | joined {xs : List (CompositionPad K)} (full : ∀ r, r ∈ xs) (x value : K) :
      Target B K (CompositionPad K) xs
  | fri {xs : List (CompositionPad K)} (full : ∀ r, r ∈ xs)
      (offset : CompositionPad K) (challenges : Fin 5 → K)
      (stage : Fin 6) (x value : K) : Target B K (CompositionPad K) xs

variable {B K R C : Type} [Field B] [Field K] {xs : List C}

def matchAt (m : Map B K) (q : Target B K C xs) (c : C) : Bool :=
  match q with
  | .absent => false
  | .label _ v => decide (c = v)
  | .trace _ cols x _ v => decide (row m cols c x = v)
  | .joined _ x v => decide (padEval identityMap c x = v)
  | .fri _ offset beta stage x v =>
    decide (friCoordinate (List.ofFn (fun j => c j + offset j)) beta stage x = some v)

def hit (m : Map B K) (q : Target B K C xs) (extra : C → Bool) (c : C) :=
  extra c && matchAt m q c

variable [CommRing R] [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]
variable (e : HybridExample.Embedding R) (m : Map B K) (s : FieldSizes B K)
  (distinct : s.extension.Nodup)

omit [OrderedRing R] in
include distinct in
theorem measured (pos : 0 < xs.length) (nd : xs.Nodup) (q : Target B K C xs)
    (extra : C → Bool) :
    Nonempty (Sources.Case B K ((uniform e xs pos).avg fun c => mark R (hit m q extra c))) := by
  cases q with
  | absent =>
    refine ⟨.empty ?_⟩
    simp only [hit,matchAt,Bool.and_false,mark,Bool.false_eq_true,if_false,Law.const]
  | label large v =>
    refine ⟨.label (source e pos nd _) large v ?_⟩
    intro c _ ok
    simp only [source,hit,matchAt,Bool.and_eq_true,decide_eq_true_eq] at ok
    exact ok.2
  | trace full cols x off v =>
    refine ⟨.trace m s cols x off (source e pos nd _) full v ?_⟩
    intro c ok
    simp only [source,hit,matchAt,Bool.and_eq_true,decide_eq_true_eq] at ok
    exact ok.2
  | joined full x v =>
    refine ⟨.joined s distinct x (source e pos nd _) full v ?_⟩
    intro c ok
    simp only [source,hit,matchAt,Bool.and_eq_true,decide_eq_true_eq] at ok
    exact ok.2
  | fri full offset beta stage x v =>
    refine ⟨.fri s distinct (source e pos nd _) full offset beta stage x v ?_⟩
    intro c ok
    simp only [source,hit,matchAt,Bool.and_eq_true,decide_eq_true_eq] at ok
    exact ok.2

end
end Fastpq.Security.RawTargets


