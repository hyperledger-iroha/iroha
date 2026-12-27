import Fastpq.Security.PrivacyEntropy
import Fastpq.QueryPathsAlgebra

/-! Constant translations through the actual five coefficient folds. All fold
challenges are fixed in advance. A single prescribed evaluation in any input,
intermediate or terminal polynomial fixes the initial constant coefficient. -/

-- Rust: crates/fastpq_prover/src/backend/deep_coefficient_replay.rs::fn fold_coefficients(
-- Rust: crates/fastpq_prover/src/backend/deep_coefficient_replay.rs::fn fiber(&self,
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_fri_layers<
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:

namespace Fastpq.Security
open Lean.Grind Fastpq.Algebra Fastpq.FixedView
open Sumeragi.Availability.Interpolation (evaluate)
variable {K : Type} [Field K]

/-- Add to coefficient zero, leaving the remaining coefficients intact. -/
def shiftConstant (c : K) : List K → List K
  | [] => []
  | a :: tail => (a + c) :: tail

theorem shiftedEvaluation (c x : K) {p : List K} (nonempty : 0 < p.length) :
    evaluate (shiftConstant c p) x = evaluate p x + c := by
  cases p with
  | nil => simp at nonempty
  | cons a p => simp only [shiftConstant, evaluate]; grind only

/-- The first block alone changes, and its first term enters with unit weight. -/
theorem shiftedFold {r n : Nat} {β : K} {p q : List K}
    (folded : fold r n β p = some q) (c : K) :
    fold r n β (shiftConstant c p) = some (shiftConstant c q) := by
  obtain ⟨pos, width, size⟩ := foldExtent folded
  cases r with
  | zero => contradiction
  | succ r =>
    cases n with
    | zero =>
      have empty := List.length_eq_zero_iff.mp (by simpa using width)
      subst p
      rw [shiftConstant, folded, List.length_eq_zero_iff.mp size, shiftConstant]
    | succ n =>
      cases p with
      | nil => simp at width
      | cons a tail =>
        simp only [fold, width, pos, and_self, if_true, Option.some.injEq] at folded
        subst q
        have same : (shiftConstant c (a :: tail)).length = (n+1)*(r+1) := width
        rw [fold, if_pos (And.intro pos same)]
        apply congrArg some
        change (a + c + β * evaluate (tail.take r) β) :: _ =
          ((a + β * evaluate (tail.take r) β) + c) :: _
        congr 1
        grind only

/-- The five exact q77 calls, retaining each input polynomial as well as
the two coefficients of the terminal. -/
def friLayers (p : List K) (β : Fin 5 → K) : Option (List (List K)) := do
  let a ← fold 16 8192 (β 0) p
  let b ← fold 16 512 (β 1) a
  let d ← fold 8 64 (β 2) b
  let e ← fold 8 8 (β 3) d
  let q ← fold 4 2 (β 4) e
  return [p,a,b,d,e,q]

/-- Each of the five layers and the terminal receives exactly the same additive
offset. This holds for arbitrary challenges, even when a challenge is zero. -/
theorem shiftedLayers (p : List K) (size : p.length = 131072) (β : Fin 5 → K) :
    ∃ layers : List (List K), friLayers p β = some layers ∧
      layers.length = 6 ∧ (∀ q ∈ layers, 0 < q.length) ∧
      ∀ c, friLayers (shiftConstant c p) β = some (layers.map (shiftConstant c)) := by
  obtain ⟨a,ha,la⟩ := foldComplete (r := 16) (n := 8192) (β 0) (by decide) size
  obtain ⟨b,hb,lb⟩ := foldComplete (r := 16) (n := 512) (β 1) (by decide) la
  obtain ⟨d,hd,ld⟩ := foldComplete (r := 8) (n := 64) (β 2) (by decide) lb
  obtain ⟨e,he,le⟩ := foldComplete (r := 8) (n := 8) (β 3) (by decide) ld
  obtain ⟨q,hq,lq⟩ := foldComplete (r := 4) (n := 2) (β 4) (by decide) le
  refine ⟨[p,a,b,d,e,q], by simp [friLayers,ha,hb,hd,he,hq],rfl,?_,?_⟩
  · intro u hu
    simp only [List.mem_cons,List.not_mem_nil,or_false] at hu
    rcases hu with rfl|rfl|rfl|rfl|rfl|rfl <;> omega
  · intro c
    simp [friLayers, shiftedFold ha c, shiftedFold hb c, shiftedFold hd c,
      shiftedFold he c, shiftedFold hq c]

def friCoordinate (p : List K) (β : Fin 5 → K) (i : Fin 6) (x : K) : Option K := do
  let layers ← friLayers p β
  let q ← layers[i.val]?
  return evaluate q x

/-- Evaluation at any fixed point of any of the six codewords has unit
sensitivity to the original coefficient zero. -/
theorem friShift (p : List K) (size : p.length = 131072)
    (β : Fin 5 → K) (i : Fin 6) (x : K) :
    ∃ v, friCoordinate p β i x = some v ∧
      ∀ c, friCoordinate (shiftConstant c p) β i x = some (v+c) := by
  obtain ⟨layers,base,len,positive,shift⟩ := shiftedLayers p size β
  have lt : i.val < layers.length := len.symm ▸ i.isLt
  let q := layers[i.val]
  have hq : q ∈ layers := List.getElem_mem lt
  refine ⟨evaluate q x, ?_, fun c => ?_⟩
  · simp [friCoordinate,base,List.getElem?_eq_getElem lt,q]
  · simp [friCoordinate,shift c,List.getElem?_eq_getElem lt, q, shiftedEvaluation c x (positive q hq)]

/-- Translation reaches the terminal returned by the producer's original
profileFold and all 128 verifier coordinates in their actual order. -/
theorem shiftedTerminal [IsCharP K QuerySampler.modulus] (p : List K)
    (size : p.length = 131072) (β : Fin 5 → K) :
    ∃ q, profileFold p (β 0) (β 1) (β 2) (β 3) (β 4) = some q ∧ ∀ c,
      profileFold (shiftConstant c p) (β 0) (β 1) (β 2) (β 3) (β 4) = some (shiftConstant c q) ∧
      QueryPathsAlgebra.terminalVector (shiftConstant c q) =
        (QueryPathsAlgebra.terminalVector q).map (fun a => a+c) := by
  obtain ⟨a,ha,la⟩ := foldComplete (r := 16) (n := 8192) (β 0) (by decide) size
  obtain ⟨b,hb,lb⟩ := foldComplete (r := 16) (n := 512) (β 1) (by decide) la
  obtain ⟨d,hd,ld⟩ := foldComplete (r := 8) (n := 64) (β 2) (by decide) lb
  obtain ⟨e,he,le⟩ := foldComplete (r := 8) (n := 8) (β 3) (by decide) ld
  obtain ⟨q,hq,lq⟩ := foldComplete (r := 4) (n := 2) (β 4) (by decide) le
  refine ⟨q,by simp [profileFold,ha,hb,hd,he,hq], fun c => ⟨?_,?_⟩⟩
  · simp [profileFold, shiftedFold ha c, shiftedFold hb c, shiftedFold hd c,
      shiftedFold he c, shiftedFold hq c]
  · have pos : 0 < q.length := by omega
    simp only [QueryPathsAlgebra.terminalVector, List.map_map, Function.comp_def,
      shiftedEvaluation c _ pos]

def changeFirst {n : Nat} (c : K) (r : Fin n → K) (i : Fin n) : K :=
  if i.val = 0 then r i + c else r i

theorem changeFirstCoefficients {n : Nat} (c : K) (r d : Fin n → K) :
    List.ofFn (fun i => changeFirst c r i + d i) =
      shiftConstant c (List.ofFn (fun i => r i + d i)) := by
  cases n with
  | zero => simp [shiftConstant]
  | succ n =>
    rw [List.ofFn_succ, List.ofFn_succ (f := fun i => r i + d i), shiftConstant]
    simp only [changeFirst, Fin.val_zero, if_pos, Fin.val_succ, Nat.succ_ne_zero, if_false]
    congr 1
    grind only

/-- Fix every other coin, including the DEEP coefficient offset and all fold
challenges. For any single address forcing even one evaluation of one layer,
inject all (scalar, winning composition pad) pairs into the full pad space.
A subset of successful evaluations is allowed, e.g. an unreached address
contributes no hit. The count gives probability at most 1/|K|. -/
theorem friAddressCount (scalars : List K) (unique : scalars.Nodup)
    (pads : List (CompositionPad K)) (distinct : pads.Nodup) (complete : ∀ p, p ∈ pads)
    (offset : CompositionPad K) (β : Fin 5 → K) (i : Fin 6) (x target : K)
    (hit : CompositionPad K → Bool)
    (forces : ∀ p ∈ pads, hit p →
      friCoordinate (List.ofFn (fun j => p j + offset j)) β i x = some target) :
    scalars.length * pads.countP hit ≤ pads.length := by
  have translated (p : CompositionPad K) (hp : p ∈ pads) (win : hit p) (c : K) :
      friCoordinate (List.ofFn (fun j => changeFirst c p j + offset j)) β i x =
        some (target+c) := by
    rw [changeFirstCoefficients]
    obtain ⟨v,hv,shift⟩ := friShift (List.ofFn (fun j => p j + offset j))
      List.length_ofFn β i x
    have eq := Option.some.inj (hv.symm.trans (forces p hp win))
    rw [← eq, shift]
  rw [List.countP_eq_length_filter, ← pairCount]
  apply countInjection (pairsDistinct unique (List.Pairwise.filter _ distinct))
    (fun p => changeFirst p.1 p.2) _ (fun _ _ => complete _)
  intro a ha b hb eq
  obtain ⟨c,a⟩ := a
  obtain ⟨d,b⟩ := b
  obtain ⟨ha,wa⟩ := List.mem_filter.mp (inPairs.mp ha).2
  obtain ⟨hb,wb⟩ := List.mem_filter.mp (inPairs.mp hb).2
  have first := translated a ha wa c
  change changeFirst c a = changeFirst d b at eq
  rw [eq, translated b hb wb] at first
  have add := Option.some.inj first
  have same : c = d := by grind only
  subst d
  refine Prod.ext rfl ?_
  funext j
  have row := congrFun eq j
  change a j = b j
  unfold changeFirst at row
  split at row <;> grind only

/-- The q77 extension-field census specialized to the previous event count. -/
theorem friPreAddress {B : Type} (s : FieldSizes B K) (uniqueK : s.extension.Nodup)
    (pads : List (CompositionPad K)) (distinct : pads.Nodup) (complete : ∀ p, p ∈ pads)
    (offset : CompositionPad K) (β : Fin 5 → K) (i : Fin 6) (x target : K)
    (hit : CompositionPad K → Bool)
    (forces : ∀ p, hit p →
      friCoordinate (List.ofFn (fun j => p j + offset j)) β i x = some target) :
    QuerySampler.modulus^4 * pads.countP hit ≤ pads.length := by
  have h := friAddressCount s.extension uniqueK pads distinct complete offset β i x target hit
    (fun p _ => forces p)
  rw [s.quartic,s.baseCount] at h
  exact h

open Fastpq.QueryPaths Fastpq.QueryPathsAlgebra

/-- In the actual coefficient oracle builder the same translation acts on
each strided fiber, in its transmitted order, even when query paths merge. -/
theorem shiftedOracles [IsCharP K QuerySampler.modulus] (p : List K)
    (size : p.length = 131072) (β : Fin 5 → K) (auth : Nat → Leaves K → Bool)
    (os : List (Oracle K)) (q : List K)
    (base : coefficientOracles p (β 0) (β 1) (β 2) (β 3) (β 4) auth = some (os,q))
    (c : K) :
    ∃ shifted, coefficientOracles (shiftConstant c p) (β 0) (β 1) (β 2) (β 3) (β 4) auth =
        some (shifted,shiftConstant c q) ∧
      (∀ g, shifted.map (fun o => o.fiber g) = os.map (fun o => (o.fiber g).map (fun t => t+c))) ∧
      terminalVector (shiftConstant c q) = (terminalVector q).map (fun t => t+c) := by
  obtain ⟨a,ha,la⟩ := foldComplete (r := 16) (n := 8192) (β 0) (by decide) size
  obtain ⟨b,hb,lb⟩ := foldComplete (r := 16) (n := 512) (β 1) (by decide) la
  obtain ⟨d,hd,ld⟩ := foldComplete (r := 8) (n := 64) (β 2) (by decide) lb
  obtain ⟨e,he,le⟩ := foldComplete (r := 8) (n := 8) (β 3) (by decide) ld
  obtain ⟨u,hu,lu⟩ := foldComplete (r := 4) (n := 2) (β 4) (by decide) le
  simp [coefficientOracles,ha,hb,hd,he,hu] at base
  obtain ⟨rfl,rfl⟩ := base
  have p₀ : 0 < p.length := by omega
  have p₁ : 0 < a.length := by omega
  have p₂ : 0 < b.length := by omega
  have p₃ : 0 < d.length := by omega
  have p₄ : 0 < e.length := by omega
  have p₅ : 0 < u.length := by omega
  simp [coefficientOracles, shiftedFold ha c, shiftedFold hb c, shiftedFold hd c,
    shiftedFold he c, shiftedFold hu c, oracle, terminalVector, List.map_map, Function.comp_def,
    shiftedEvaluation c _ p₀, shiftedEvaluation c _ p₁, shiftedEvaluation c _ p₂,
    shiftedEvaluation c _ p₃, shiftedEvaluation c _ p₄, shiftedEvaluation c _ p₅]

end Fastpq.Security
