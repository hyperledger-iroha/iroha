import Sumeragi.AvailabilityNativeField
import Sumeragi.AvailabilityFieldCoefficients
import Sumeragi.AvailabilityWeightWorkspace

/-! The seed and selected-basis workspace supply the actual ordered word slice
consumed by the table-driven RS16 coefficient writer. -/
namespace Sumeragi.Availability.FieldWeights

open Lean.Grind Interpolation
open NativeField (Word)
open FieldTableBuild (Tables Correct)

private def point (i : Nat) : Word := ⟨Codec.nativePoint i⟩

open NativeField (point_power)

private theorem generator_nonzero : NativeField.interpretation.x ≠ 0 :=
  fun eq => FieldCycle.nonzero 1 (congrArg Word.val eq)

/-- The word representation of one selected node's inverse denominator. -/
def weightWord (nodes : List UInt16) (x : UInt16) : UInt16 :=
  (WeightWorkspace.inverseDenominator (nodes.map Word.mk) (Word.mk x)).val

/-- Coefficient of the input word at x for this target and basis. -/
def coefficient (nodes : List UInt16) (target x : UInt16) : Word :=
  let points := nodes.map Word.mk
  (factors points (Word.mk target) * (Word.mk target - Word.mk x)⁻¹) *
    WeightWorkspace.inverseDenominator points (Word.mk x)

/-- Raw systematic weights for parity regeneration, from the caller's scratch. -/
def systematic (scratch : List UInt16) : Option (List UInt16) :=
  (SeedBuffer.initializeWeights NativeField.interpretation.x (scratch.map Word.mk)).map
    (List.map Word.val)

/-- The selected-basis workspace in word form, including the no-erasure branch. -/
def selected (g : Shape) (slots : Slots) (s : Nat) (scratch : List UInt16) : Option (List UInt16) :=
  let present := fun i => (slots s i).isSome
  let gaps := (WeightBasis.missing g.k present).map point
  let nodes := (Codec.selected g slots s).map point
  (WeightWorkspace.select NativeField.interpretation.x (WeightBasis.retained g.k present) gaps
    nodes (scratch.map Word.mk)).map (List.map Word.val)

private theorem geometric (k : Nat) : SystematicWeights.nodes NativeField.interpretation.x k =
    ((List.range k).map Codec.nativePoint).map Word.mk := by
  simp only [SystematicWeights.nodes, List.map_map, Function.comp_def, point_power]

/-- Every initialized systematic entry is in node order through the final legal field index. -/
theorem systematic_correct (scratch : List UInt16) (positive : 0 < scratch.length)
    (bound : scratch.length ≤ 65535) :
    let nodes := (List.range scratch.length).map Codec.nativePoint
    systematic scratch = some (nodes.map (weightWord nodes)) := by
  let k := scratch.length
  let nodes := (List.range k).map Codec.nativePoint
  have unique : (SystematicWeights.nodes NativeField.interpretation.x k).Nodup := by
    rw [geometric]
    apply List.pairwise_iff_getElem.mpr
    intro i j hi hj different
    simp only [List.length_map, List.length_range] at hi hj
    simp only [List.getElem_map, List.getElem_range]
    exact fun eq => Nat.ne_of_lt different
      (FieldCycle.injective (by omega) (by omega) (Word.mk.inj eq))
  obtain ⟨out, ran, size, values⟩ := SeedBuffer.initialized generator_nonzero (NativeField.charTwo 1)
    (scratch.map Word.mk) (by simpa using positive) (by simpa using bound) (by simpa using unique)
  change (SeedBuffer.initializeWeights _ _).map _ = some (nodes.map (weightWord nodes))
  rw [ran, Option.map_some]
  apply congrArg some
  apply List.ext_getElem?
  intro i
  by_cases inside : i < k
  · have entry := values i (by simpa only [List.length_map] using inside)
    simp only [List.length_map, geometric, ← point_power, List.getElem?_map, entry]
    simp [nodes, List.getElem?_range inside, weightWord, WeightWorkspace.inverseDenominator, k]
  · have past : out.length ≤ i := by simp only [List.length_map] at size; omega
    have ns : nodes.length ≤ i := by simpa [nodes] using Nat.le_of_not_gt inside
    simp [List.getElem?_eq_none past, List.getElem?_eq_none ns]

/-- With all systematic rows available, the caller copies them and keeps all scratch bytes. -/
theorem all_data {g : Shape} {slots : Slots} {s : Nat} (scratch : List UInt16)
    (complete : WeightBasis.missing g.k (fun i => (slots s i).isSome) = []) :
    selected g slots s scratch = some scratch ∧ ∀ i < g.k, (slots s i).isSome = true := by
  exact ⟨by simp [selected, complete, WeightWorkspace.select, List.map_map, Function.comp_def],
    WeightWorkspace.no_missing_row complete⟩

/-- At a missing systematic output the retained and added parity nodes give
the coefficient writer's exact weight words, for arbitrary initial scratch. -/
theorem selected_correct {g : Shape} {slots : Slots} {s target : Nat} (cap : g.width ≤ 32)
    (layout : g.k ≤ g.width) (ready : Ready g.stripes g.width g.k slots) (stripe : s < g.stripes)
    (system : target < g.k) (absent : target ∉ Codec.selected g slots s)
    (scratch : List UInt16) (size : scratch.length = g.k) :
    let nodes := (Codec.selected g slots s).map Codec.nativePoint
    selected g slots s scratch = some (nodes.map (weightWord nodes)) := by
  let r := Codec.nativeRepresentation (g := g) cap NativeField.interpretation.embed
    (fun _ _ eq => NativeField.embed_injective eq)
  let present := fun i => (slots s i).isSome
  have gap : target ∈ WeightBasis.missing g.k present := by
    apply List.mem_filter.mpr
    refine ⟨List.mem_range.mpr system, ?_⟩
    cases h : present target with
    | false => rfl
    | true =>
      exfalso
      apply absent
      rw [(WeightBasis.selected_partition layout ready stripe).1]
      exact List.mem_append_left _ (List.mem_filter.mpr ⟨List.mem_range.mpr system, h⟩)
  have hasGap : ((WeightBasis.missing g.k present).map point).isEmpty = false :=
    List.isEmpty_eq_false_iff.mpr (List.ne_nil_of_mem (List.mem_map_of_mem (f := point) gap))
  let pts := (Codec.selected g slots s).map point
  have replaced : WeightWorkspace.replace NativeField.interpretation.x (WeightBasis.retained g.k present)
      ((WeightBasis.missing g.k present).map point) pts (scratch.map Word.mk) =
      some (pts.map (WeightWorkspace.inverseDenominator pts)) :=
    WeightWorkspace.replace_ready r _ generator_nonzero (NativeField.charTwo 1)
      (fun i _ => point_power i) layout (by omega) (by omega) ready stripe _
      (by simpa only [List.length_map] using size)
  change (WeightWorkspace.select _ _ ((WeightBasis.missing g.k present).map point) pts _).map _ = _
  rw [WeightWorkspace.select, hasGap, if_neg (by decide), replaced]
  simp only [pts, Option.map_some, weightWord, List.map_map, Function.comp_def, point]
  rfl

private theorem compute_from_weights {t : Tables} (ok : Correct t) (target : UInt16)
    (nodes dest : List UInt16) (workspace : Option (List UInt16))
    (initialized : workspace = some (nodes.map (weightWord nodes)))
    (size : dest.length = nodes.length) (absent : target ∉ nodes) :
    ∃ words, workspace.bind (fun weights => FieldCoefficients.compute t target nodes weights dest) = some words ∧
      words.map Word.mk = nodes.map (coefficient nodes target) := by
  rw [initialized]
  exact FieldCoefficients.compute_correct ok NativeField.interpretation target nodes dest
    (weightWord nodes) size absent

/-- The missing-data pass consumes the selected workspace, producing all Lagrange
coefficients in first-k selection order. No incoming scratch value is prescribed. -/
theorem compute_selected {t : Tables} (ok : Correct t) {g : Shape} {slots : Slots} {s target : Nat}
    (cap : g.width ≤ 32) (layout : g.k ≤ g.width) (ready : Ready g.stripes g.width g.k slots)
    (stripe : s < g.stripes) (system : target < g.k) (absent : target ∉ Codec.selected g slots s)
    (scratch dest : List UInt16) (ss : scratch.length = g.k) (ds : dest.length = g.k) :
    let nodes := (Codec.selected g slots s).map Codec.nativePoint
    ∃ words, (selected g slots s scratch).bind (fun weights =>
      FieldCoefficients.compute t (Codec.nativePoint target) nodes weights dest) = some words ∧
        words.map Word.mk = nodes.map (coefficient nodes (Codec.nativePoint target)) := by
  obtain ⟨count, _, valid⟩ := Codec.basisFacts ready stripe
  apply compute_from_weights ok _ _ _ _ (selected_correct cap layout ready stripe system absent scratch ss)
    (by simpa [count] using ds)
  intro mem
  obtain ⟨i, member, equal⟩ := List.mem_map.mp mem
  have same := Codec.nativePoint_inj (Nat.lt_of_lt_of_le (valid i member).1 cap)
    (Nat.lt_of_lt_of_le system (Nat.le_trans layout cap)) equal
  exact absent (same ▸ member)

/-- The parity-regeneration pass seeds the systematic weights before computing
the parity row. This also covers stripes with all systematic inputs. -/
theorem compute_parity {t : Tables} (ok : Correct t) (k target : Nat) (positive : 0 < k)
    (parity : k ≤ target) (bound : target < 65535) (scratch dest : List UInt16)
    (ss : scratch.length = k) (ds : dest.length = k) :
    let nodes := (List.range k).map Codec.nativePoint
    ∃ words, (systematic scratch).bind (fun weights =>
      FieldCoefficients.compute t (Codec.nativePoint target) nodes weights dest) = some words ∧
        words.map Word.mk = nodes.map (coefficient nodes (Codec.nativePoint target)) := by
  apply compute_from_weights ok _ _ _ _
    (by simpa [ss] using systematic_correct scratch (by omega) (by omega)) (by simpa using ds)
  intro member
  obtain ⟨i, hi, eq⟩ := List.mem_map.mp member
  have lt := List.mem_range.mp hi
  have same := FieldCycle.injective (by omega) bound eq
  omega

end Sumeragi.Availability.FieldWeights
