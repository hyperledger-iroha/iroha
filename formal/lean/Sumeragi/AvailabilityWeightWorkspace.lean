import Sumeragi.AvailabilityWeightBasis
import Sumeragi.AvailabilityWeightCompaction
import Sumeragi.AvailabilitySeedBuffer

/-! Contents of the compact decoder's mutable interpolation-weight workspace. -/
namespace Sumeragi.Availability.WeightWorkspace

open SelectedWeights
open WeightBasis
variable {F : Type u} [Lean.Grind.Field F] [DecidableEq F]

/-- The expected entry at a selected field point, in basis order. -/
def inverseDenominator (nodes : List F) (x : F) : F :=
  (Interpolation.factors (nodes.erase x) x)⁻¹

private theorem retainedEntry {system kept gaps added nodes : List F}
    (charTwo : (1 : F) + 1 = 0) (old : system.Perm (kept ++ gaps))
    (order : nodes = kept ++ added) (systemUnique : system.Nodup) (unique : nodes.Nodup)
    {x : F} (member : x ∈ kept) :
    checkedRetained gaps added (inverseDenominator system x) x = some (inverseDenominator nodes x) := by
  have check := checkedCorrection_eq (removed := gaps) charTwo (List.Perm.of_eq order) unique
    (inverseDenominator system) x
  have spec := (corrected_spec old (List.Perm.of_eq order) systemUnique unique
    (inverseDenominator system) (fun _ _ => rfl) x).2
  simpa only [checkedCorrection, if_pos member, spec, inverseDenominator] using check

private theorem parityEntry {system kept gaps added nodes : List F}
    (charTwo : (1 : F) + 1 = 0) (old : system.Perm (kept ++ gaps))
    (order : nodes = kept ++ added) (systemUnique : system.Nodup) (unique : nodes.Nodup)
    {x : F} (member : x ∈ added) :
    checkedParity nodes x = some (inverseDenominator nodes x) := by
  have absent : x ∉ kept := fun h =>
    (List.nodup_append.mp (order ▸ unique)).2.2 x h x member rfl
  have check := checkedCorrection_eq (removed := gaps) charTwo (List.Perm.of_eq order) unique
    (inverseDenominator system) x
  have spec := (corrected_spec old (List.Perm.of_eq order) systemUnique unique
    (inverseDenominator system) (fun _ _ => rfl) x).2
  simpa only [checkedCorrection, if_neg absent, spec, inverseDenominator] using check

/-- With no missing systematic rows the native caller copies those rows and has
no interpolation lookup on the existing weight workspace, even after a prior stripe. -/
theorem no_missing_row {g : Shape} {slots : Slots} {s : Nat}
    (complete : missing g.k (fun i => (slots s i).isSome) = []) :
    ∀ i < g.k, (slots s i).isSome = true := by
  intro i inside
  cases present : slots s i with
  | some b => rfl
  | none =>
    have mem : i ∈ missing g.k (fun j => (slots s j).isSome) :=
      List.mem_filter.mpr ⟨List.mem_range.mpr inside, by simp [present]⟩
    simp [complete] at mem

/-- The weight writes performed by `selected_weights`, using the actual list of
systematic survivors and the parity slice after the retained prefix. -/
def replace (generator : F) (indices : List Nat) (gaps nodes scratch : List F) : Option (List F) := do
  let seed ← SeedBuffer.initializeWeights generator scratch
  let added := nodes.drop (WeightRules.presentCount scratch.length gaps.length)
  WeightCompaction.runNodes indices gaps.length seed nodes
    (fun x w => checkedRetained gaps added w x) (checkedParity nodes)

/-- Starting with any contents of the correct length, the seeded and compacted
weight slice holds the exact inverse denominators in first-k selection order. -/
theorem replace_ready {g : Shape} (r : Codec.Representation F g) (generator : F)
    (nonzero : generator ≠ 0) (charTwo : (1 : F) + 1 = 0)
    (points : ∀ i < g.width, r.point i = generator ^ i)
    {slots : Slots} {s : Nat} (layout : g.k ≤ g.width)
    (positive : 0 < g.k) (bounded : g.k ≤ 65535)
    (ready : Ready g.stripes g.width g.k slots) (hs : s < g.stripes)
    (scratch : List F) (size : scratch.length = g.k) :
    let present := fun i => (slots s i).isSome
    let indices := retained g.k present
    let gaps := (missing g.k present).map r.point
    let nodes := (Codec.selected g slots s).map r.point
    replace generator indices gaps nodes scratch = some (nodes.map (inverseDenominator nodes)) := by
  let present := fun i => (slots s i).isSome
  let indices := retained g.k present
  let gaps := (missing g.k present).map r.point
  let nodes := (Codec.selected g slots s).map r.point
  let kept := indices.map r.point
  let added := (parity g.k g.width present).map r.point
  let system := (List.range g.k).map r.point
  change replace generator indices gaps nodes scratch = some (nodes.map _)
  have hbound (i) (hi : i ∈ indices) : i < g.k := List.mem_range.mp (List.mem_filter.mp hi).1
  have sysEq : system = SystematicWeights.nodes generator g.k :=
    List.map_congr_left (fun _ mem => points _ (Nat.lt_of_lt_of_le (List.mem_range.mp mem) layout))
  have sysUnique : system.Nodup := Codec.distinctPoints r List.nodup_range
    (fun _ mem => Nat.lt_of_lt_of_le (List.mem_range.mp mem) layout)
  have old : system.Perm (kept ++ gaps) := by
    simpa only [system, kept, indices, gaps, List.map_append] using
      ((partition g.k present).symm.map r.point)
  have order : nodes = kept ++ added := by
    simpa only [nodes, kept, indices, added, List.map_append] using
      congrArg (List.map r.point) (selected_partition layout ready hs).1
  obtain ⟨total, distinct, valid⟩ := Codec.basisFacts ready hs
  have unique : nodes.Nodup := Codec.distinctPoints r distinct (fun i mem => (valid i mem).1)
  have count : nodes.length = g.k := by simpa only [nodes, List.length_map] using total
  have counts : indices.length + gaps.length = g.k := by
    simpa only [indices, gaps, List.length_append, List.length_map, List.length_range] using
      (partition g.k present).length_eq
  have prefixSize : kept.length = indices.length := List.length_map r.point
  have boundary : WeightRules.presentCount scratch.length gaps.length = kept.length := by
    rw [WeightRules.presentCount, size, prefixSize]; omega
  obtain ⟨seed, init, same, atSeed⟩ := SeedBuffer.initialized nonzero charTwo scratch
    (size ▸ positive) (size ▸ bounded) (by simpa only [size, ← sysEq] using sysUnique)
  have tailNodes : nodes.drop kept.length = added := by rw [order]; exact List.drop_left
  simp only [replace, init, boundary, tailNodes]
  apply WeightCompaction.runNodes_correct
  · simp [same, size, count]
  · omega
  · exact (List.pairwise_lt_range).filter _
  · intro i hi; rw [same, size]; exact hbound i hi
  · intro slot i input
    have mem := List.mem_of_getElem? input
    have ix := hbound i mem
    obtain ⟨slotBound, _⟩ := List.getElem?_eq_some_iff.mp input
    have seedRead : seed[i]? = some (inverseDenominator system (r.point i)) := by
      simpa only [size, inverseDenominator, sysEq, points i (Nat.lt_of_lt_of_le ix layout)] using
        atSeed i (by omega)
    have nodeRead : nodes[slot]? = some (r.point i) := by
      rw [order, List.getElem?_append_left (by omega)]
      simp only [kept, List.getElem?_map, input, Option.map_some]
    rw [seedRead, Option.bind_some, nodeRead, Option.bind_some]
    simpa only [List.getElem?_map, nodeRead, Option.map_some] using
      retainedEntry charTwo old order sysUnique unique (List.mem_map_of_mem (f := r.point) mem)
  · intro slot after hslot
    have inside : slot < nodes.length := by omega
    let x := nodes[slot]
    have nodeRead : nodes[slot]? = some x := List.getElem?_eq_getElem inside
    have addRead : added[slot-kept.length]? = some x := by
      simpa only [order, List.getElem?_append_right (by omega : kept.length ≤ slot)] using nodeRead
    rw [nodeRead, Option.bind_some]
    simpa only [List.getElem?_map, nodeRead, Option.map_some] using
      parityEntry charTwo old order sysUnique unique (List.mem_of_getElem? addRead)

/-- `select_basis` skips weight setup when every systematic coordinate is
present. A later stripe may therefore retain scratch from an earlier one. -/
def select (generator : F) (indices : List Nat) (gaps nodes scratch : List F) : Option (List F) :=
  if gaps.isEmpty then some scratch else replace generator indices gaps nodes scratch

/-- The all-data path keeps the previous workspace and can copy every
systematic row from the current stripe, including after erasures in a prior stripe. -/
theorem all_data_keeps_scratch {g : Shape} {slots : Slots} {s : Nat}
    (point : Nat → F) (generator : F) (nodes scratch : List F)
    (complete : missing g.k (fun i => (slots s i).isSome) = []) :
    select generator (retained g.k (fun i => (slots s i).isSome))
      ((missing g.k (fun i => (slots s i).isSome)).map point) nodes scratch = some scratch ∧
      ∀ i < g.k, (slots s i).isSome = true := by
  exact ⟨by simp [complete, select], no_missing_row complete⟩

/-- Read a weight at the slot paired with its selected node. -/
def lookup (nodes weights : List F) (x : F) : F :=
  ((nodes.idxOf? x).bind (fun i => weights[i]?)).getD 0

private theorem lookup_computed (nodes : List F) {x : F} (member : x ∈ nodes) :
    lookup nodes (nodes.map (inverseDenominator nodes)) x = inverseDenominator nodes x := by
  cases read : nodes.idxOf? x with
  | none => exact False.elim ((List.idxOf?_eq_none_iff.mp read) member)
  | some i =>
    obtain ⟨bound, value, _⟩ := List.idxOf?_eq_some_iff.mp read
    simp [lookup, read, List.getElem?_eq_getElem bound, value]

/-- The computed weight slice implements the symbol equation required by
`Codec.Candidate.missingData` for arbitrary offered bytes, including a faulty
author's inputs. The basis and weights here are the output described by `replace_ready`. -/
theorem combine_from_table {g : Shape} (r : Codec.Representation F g) (basis : List Nat)
    (row : Nat → Bytes) (col target : Nat) :
    let nodes := basis.map r.point
    Interpolation.nativeRow nodes (lookup nodes (nodes.map (inverseDenominator nodes)))
      (Codec.sample r row col) (r.point target) = Codec.combine r basis row col target := by
  exact Interpolation.nativeRow_congr_weights _ _ _ _ _ (fun _ h => lookup_computed _ h)

/-- If the decoder needs a missing systematic symbol, reading the returned
workspace by basis index gives the original polynomial value at that point.
Scratch from any previous stripe is admissible. -/
theorem recover_with_workspace {g : Shape} (r : Codec.Representation F g) (generator : F)
    (nonzero : generator ≠ 0) (charTwo : (1 : F) + 1 = 0)
    (points : ∀ i < g.width, r.point i = generator ^ i) {slots : Slots} {s target : Nat}
    (layout : g.k ≤ g.width) (positive : 0 < g.k) (bounded : g.k ≤ 65535)
    (ready : Ready g.stripes g.width g.k slots) (hs : s < g.stripes)
    (ht : target < g.k) (absent : slots s target = none)
    (scratch : List F) (size : scratch.length = g.k)
    (poly : List F) (degree : poly.length ≤ g.k) (sample : F → F) :
    let present := fun i => (slots s i).isSome
    let nodes := (Codec.selected g slots s).map r.point
    (∀ x ∈ nodes, sample x = Interpolation.evaluate poly x) →
      ∃ weights, select generator (retained g.k present) ((missing g.k present).map r.point)
          nodes scratch = some weights ∧
        Interpolation.nativeRow nodes (lookup nodes weights) sample (r.point target) =
          Interpolation.evaluate poly (r.point target) := by
  let present := fun i => (slots s i).isSome
  let nodes := (Codec.selected g slots s).map r.point
  dsimp only
  intro consistent
  have gap : target ∈ missing g.k present :=
    List.mem_filter.mpr ⟨List.mem_range.mpr ht, by simp [present, absent]⟩
  have nonempty : ((missing g.k present).map r.point).isEmpty = false := by
    apply List.isEmpty_eq_false_iff.mpr
    exact List.ne_nil_of_mem (List.mem_map_of_mem (f := r.point) gap)
  refine ⟨nodes.map (inverseDenominator nodes), ?_, ?_⟩
  · change select generator (retained g.k present) ((missing g.k present).map r.point) nodes scratch = _
    rw [select, nonempty]
    exact replace_ready r generator nonzero charTwo points layout positive bounded ready hs scratch size
  · obtain ⟨count, unique, valid⟩ := Codec.basisFacts ready hs
    refine Interpolation.nativeRowRecovers (Codec.distinctPoints r unique (fun i h => (valid i h).1)) poly
      (by simpa only [List.length_map, count] using degree) _ sample ?_ consistent _ ?_
    · exact fun _ h => lookup_computed _ h
    · intro member
      obtain ⟨i, hi, pt⟩ := List.mem_map.mp member
      have same := r.pointInj i (valid i hi).1 target (Nat.lt_of_lt_of_le ht layout) pt
      simpa only [same, absent, Option.isSome_none, Bool.false_eq_true] using (valid i hi).2

end Sumeragi.Availability.WeightWorkspace
