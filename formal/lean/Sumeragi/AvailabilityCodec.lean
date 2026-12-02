import Sumeragi.AvailabilityFrontier
import Sumeragi.AvailabilityInterpolation
import Sumeragi.AvailabilityLiveness

/-!
# From symbol interpolation to signed payload reconstruction (§12.8)

The compact decoder selects the first k occupied coordinates of each stripe. It copies the
selected rows, recovers missing systematic rows from those samples, then regenerates the
remaining parity rows from the completed systematic rows. Each symbol uses two consecutive
little-endian bytes. This file proves byte recovery for that control flow. The native field
representation, optimized per-column kernel evaluation and checked decoder return are
explicit refinement obligations.
-/

namespace Sumeragi.Availability.Codec

open Lean.Grind
open Interpolation
variable {F : Type u}

/-- Native field representations of row indices and little-endian byte pairs. -/
structure Representation (F : Type u) (g : Shape) where
  point : Nat → F
  pointInj : ∀ i < g.width, ∀ j < g.width, point i = point j → i = j
  pack : UInt8 → UInt8 → F
  packInj : ∀ a b c d, pack a b = pack c d → a = c ∧ b = d

def symbol {g : Shape} (r : Representation F g) (bytes : Bytes) (column : Nat) : F :=
  r.pack (bytes[2*column]?.getD 0) (bytes[2*column+1]?.getD 0)

/-- Symbol agreement over the exact even row length gives byte-for-byte equality. -/
private theorem byteExt {g : Shape} (r : Representation F g) {a b : Bytes} {n : Nat}
    (la : a.length = n) (lb : b.length = n) (even : n % 2 = 0)
    (equal : ∀ col < n/2, symbol r a col = symbol r b col) : a = b := by
  apply List.ext_getElem (la.trans lb.symm)
  intro i ha hb
  obtain ⟨lo, hi⟩ := r.packInj _ _ _ _ (equal (i/2) (by omega))
  by_cases lower : i = 2*(i/2)
  · rw [← lower] at lo
    simpa [List.getElem?_eq_getElem ha, List.getElem?_eq_getElem hb] using lo
  · have upper : i = 2*(i/2)+1 := by omega
    rw [← upper] at hi
    simpa [List.getElem?_eq_getElem ha, List.getElem?_eq_getElem hb] using hi

/-- The actual coordinate-order scan in line::select_basis. -/
def selected (g : Shape) (slots : Slots) (s : Nat) : List Nat :=
  ((List.range g.width).filter fun i => (slots s i).isSome).take g.k

private theorem basisFacts {g : Shape} {slots : Slots} {s : Nat}
    (ready : Ready g.stripes g.width g.k slots) (hs : s < g.stripes) :
    (selected g slots s).length = g.k ∧ (selected g slots s).Nodup ∧
    ∀ i ∈ selected g slots s, i < g.width ∧ (slots s i).isSome = true := by
  have count := Frontier.ready_iff_count.mp ready s hs
  refine ⟨List.length_take_of_le (by
    simpa [Frontier.countRows, List.countP_eq_length_filter] using count),
    (List.nodup_range.filter _).take, ?_⟩
  intro i member
  obtain ⟨bounded, held⟩ := List.mem_filter.mp (List.mem_of_mem_take member)
  exact ⟨List.mem_range.mp bounded, held⟩

private theorem distinctPoints {g : Shape} (r : Representation F g) {ix : List Nat}
    (distinct : ix.Nodup) (bounds : ∀ i ∈ ix, i < g.width) :
    (ix.map r.point).Nodup := by
  induction ix with
  | nil => simp
  | cons i ix ih =>
    obtain ⟨fresh, tail⟩ := List.nodup_cons.mp distinct
    apply List.nodup_cons.mpr
    constructor
    · intro repeated
      obtain ⟨j, mem, same⟩ := List.mem_map.mp repeated
      have eq := r.pointInj j (bounds j (.tail _ mem)) i (bounds i (.head _)) same
      exact fresh (eq ▸ mem)
    · exact ih tail (fun j mem => bounds j (.tail _ mem))

variable [Field F] [DecidableEq F]

/-- Extend a stripe's indexed byte samples to the field points. Interpolation will only
read points belonging to the basis. The value elsewhere is immaterial. -/
noncomputable def sample {g : Shape} (r : Representation F g) (row : Nat → Bytes)
    (col : Nat) (x : F) : F := by
  classical
  exact if within : ∃ i, i < g.width ∧ r.point i = x then symbol r (row within.choose) col else 0

private theorem atPoint {g : Shape} (r : Representation F g) (row : Nat → Bytes)
    (col i : Nat) (hi : i < g.width) : sample r row col (r.point i) = symbol r (row i) col := by
  classical
  have within : ∃ j, j < g.width ∧ r.point j = r.point i := ⟨i, hi, rfl⟩
  rw [sample, dif_pos within, r.pointInj _ within.choose_spec.1 i hi within.choose_spec.2]

/-- The optimized interpolation_row numerator and inverse denominators, applied to
one symbol column by kernel::combine. Only non-basis output points use this formula. -/
noncomputable def combine {g : Shape} (r : Representation F g) (ix : List Nat)
    (row : Nat → Bytes) (col i : Nat) : F :=
  let nodes := ix.map r.point
  nativeRow nodes (fun a => (factors (nodes.erase a) a)⁻¹) (sample r row col) (r.point i)

/-- Encoder-side constraints for the particular original RS16 codeword. -/
structure Encoded {g : Shape} (r : Representation F g) (rows : WordRows) : Prop where
  dataBound : g.k ≤ g.width
  even : ∀ s < g.stripes, g.rowLen s % 2 = 0
  lengthEq : ∀ s < g.stripes, ∀ i < g.width, (rows s i).length = g.rowLen s
  polynomial : ∀ s < g.stripes, ∀ col < g.rowLen s / 2, ∃ coefficients : List F,
    coefficients.length ≤ g.k ∧
    ∀ i < g.width, symbol r (rows s i) col = evaluate coefficients (r.point i)

private theorem combineRecovers {g : Shape} {r : Representation F g} {rows : WordRows}
    (word : Encoded r rows) (s : Nat) (hs : s < g.stripes) (ix : List Nat)
    (count : ix.length = g.k) (distinct : ix.Nodup) (bounded : ∀ i ∈ ix, i < g.width)
    (observed : Nat → Bytes) (agree : ∀ j ∈ ix, observed j = rows s j)
    (col : Nat) (hc : col < g.rowLen s/2) (i : Nat) (hi : i < g.width) (absent : i ∉ ix) :
    combine r ix observed col i = symbol r (rows s i) col := by
  obtain ⟨poly, degree, values⟩ := word.polynomial s hs col hc
  rw [values i hi]
  apply nativeRowRecovers (distinctPoints r distinct bounded)
  · simpa [count] using degree
  · intro _ _; rfl
  · intro x mem
    obtain ⟨j, hj, rfl⟩ := List.mem_map.mp mem
    rw [atPoint r observed col j (bounded j hj), agree j hj, values j (bounded j hj)]
  · intro mem
    obtain ⟨j, hj, eq⟩ := List.mem_map.mp mem
    exact absent (r.pointInj j (bounded j hj) i hi eq ▸ hj)

/-- One funded candidate computation. These equations are local descriptions of the byte
kernels, independent of the original codeword, polynomial, payload or desired output. -/
structure Candidate {g : Shape} (r : Representation F g) (slots : Slots)
    (out : WordRows) : Prop where
  lengthEq : ∀ s < g.stripes, ∀ i < g.width, (out s i).length = g.rowLen s
  copy : ∀ s < g.stripes, ∀ i ∈ selected g slots s, out s i = (slots s i).getD []
  missingData : ∀ s < g.stripes, ∀ i < g.k, i ∉ selected g slots s →
    ∀ col < g.rowLen s/2, symbol r (out s i) col =
      combine r (selected g slots s) (fun j => (slots s j).getD []) col i
  regenerateParity : ∀ s < g.stripes, ∀ i < g.width, g.k ≤ i → i ∉ selected g slots s →
    ∀ col < g.rowLen s/2, symbol r (out s i) col = combine r (List.range g.k) (out s) col i

/-- The original allocator and shape have granted the request. Bytes of the selected
rows have the authenticated size. Candidate production and the final comparison
against every actually received slot are separate obligations of the native adapter.
The signed-table and payload checks belong to the surrounding protocol model. -/
structure Decoder {g : Shape} (r : Representation F g) (p : Primitives) where
  candidate : Slots → WordRows
  compute : ∀ slots, Ready g.stripes g.width g.k slots →
    (∀ s < g.stripes, ∀ i < g.width, ∀ bytes, slots s i = some bytes →
      bytes.length = g.rowLen s) → Candidate r slots (candidate slots)
  finish : ∀ slots, Ready g.stripes g.width g.k slots →
    Candidate r slots (candidate slots) →
    (∀ s < g.stripes, ∀ i < g.width, ∀ bytes, slots s i = some bytes →
      bytes = candidate slots s i) → p.decode g slots = some (candidate slots)

/-- The byte-row MDS condition of the temporal proof follows from symbol-level native
kernel correspondence. Both systematic and parity coordinates are recovered. -/
theorem recovers {g : Shape} {r : Representation F g} {p : Primitives} {rows : WordRows}
    (word : Encoded r rows) (decoder : Decoder r p) : Progress.Recovers p g rows := by
  intro slots ready consistent
  have computed := decoder.compute slots ready (by
    intro s hs i hi bytes held
    rw [consistent s hs i hi bytes held, word.lengthEq s hs i hi])
  have exactRows (s : Nat) (hs : s < g.stripes) :
      ∀ i < g.width, decoder.candidate slots s i = rows s i := by
    let ix := selected g slots s
    obtain ⟨count, distinct, positions⟩ := basisFacts ready hs
    have bounds (j) (hj : j ∈ ix) := (positions j hj).1
    have actual (j) (hj : j ∈ ix) : (slots s j).getD [] = rows s j := by
      have held := (positions j hj).2
      cases get : slots s j with
      | none => simp [get] at held
      | some bytes => exact consistent s hs j (bounds j hj) bytes get
    have copied (j) (hj : j ∈ ix) : decoder.candidate slots s j = rows s j :=
      (computed.copy s hs j hj).trans (actual j hj)
    have systematic (j) (hj : j < g.k) : decoder.candidate slots s j = rows s j := by
      have hb := Nat.lt_of_lt_of_le hj word.dataBound
      by_cases mem : j ∈ ix
      · exact copied j mem
      · apply byteExt r (computed.lengthEq s hs j hb) (word.lengthEq s hs j hb) (word.even s hs)
        intro col hc
        exact (computed.missingData s hs j hj mem col hc).trans
          (combineRecovers word s hs ix count distinct bounds _ actual col hc j hb mem)
    intro i hi
    by_cases data : i < g.k
    · exact systematic i data
    by_cases mem : i ∈ ix
    · exact copied i mem
    apply byteExt r (computed.lengthEq s hs i hi) (word.lengthEq s hs i hi) (word.even s hs)
    intro col hc
    exact (computed.regenerateParity s hs i hi (by omega) mem col hc).trans
      (combineRecovers word s hs (List.range g.k) (by simp) List.nodup_range
        (fun j hj => Nat.lt_of_lt_of_le (List.mem_range.mp hj) word.dataBound)
        _ (fun j hj => systematic j (List.mem_range.mp hj)) col hc i hi (by simpa using data))
  exact ⟨_, decoder.finish slots ready computed (fun s hs i hi bytes held =>
    (consistent s hs i hi bytes held).trans (exactRows s hs i hi).symm), exactRows⟩

end Sumeragi.Availability.Codec
