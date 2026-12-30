import Sumeragi.AvailabilityFieldWeights
import Sumeragi.AvailabilityKernelDecoder

/-! The two reconstruction passes consume the actual words emitted by
`interpolation_row`. The coefficient writer uses the initialized or compacted weight slice.
Shape, destination byte writes, native return and service are observed at the caller. -/
namespace Sumeragi.Availability.FieldDecoder

open Interpolation
open NativeField (Word)

/-- The same two initialized arrays serve all field arithmetic in the decoder. -/
noncomputable def tables : FieldTableBuild.Tables := Classical.choose FieldArithmetic.initialized

theorem tables_built : FieldTableBuild.build = some tables :=
  (Classical.choose_spec FieldArithmetic.initialized).1

theorem tables_correct : FieldTableBuild.Correct tables :=
  (Classical.choose_spec FieldArithmetic.initialized).2

/-- Coordinates and little-endian row symbols in the native 16-bit field. -/
def representation {g : Shape} (cap : g.width ≤ 32) : Codec.Representation Word g :=
  Codec.nativeRepresentation cap NativeField.interpretation.embed
    (fun _ _ eq => congrArg Word.val eq)

def nodeWords (ix : List Nat) := ix.map Codec.nativePoint

def coefficient (ix : List Nat) (words : List UInt16) (j : Nat) : UInt16 :=
  ((ix.idxOf? j).bind (fun slot => words[slot]?)).getD 0

private theorem coefficient_at {ix : List Nat} {words : List UInt16} {f : Nat → Word}
    (meaning : words.map Word.mk = ix.map f) {j : Nat} (member : j ∈ ix) :
    Word.mk (coefficient ix words j) = f j := by
  cases atSlot : ix.idxOf? j with
  | none => exact False.elim ((List.idxOf?_eq_none_iff.mp atSlot) member)
  | some slot =>
    obtain ⟨bound, value, _⟩ := List.idxOf?_eq_some_iff.mp atSlot
    have eq := congrArg (fun xs : List Word => xs[slot]?) meaning
    simp only [List.getElem?_map, List.getElem?_eq_getElem bound, Option.map_some, value] at eq
    cases read : words[slot]? with
    | none => simp [read] at eq
    | some w => simpa [coefficient, atSlot, read] using eq

/-- The returned coefficient slice supplies the actual multiply-accumulate
writes. Both reusable scratch slices may initially contain arbitrary words. -/
structure RowWrites (k : Nat) (workspace : List UInt16 → Option (List UInt16))
    (ix : List Nat) (source : Nat → Bytes) (target : Nat) (dest : Bytes) : Prop where
  observed : ∃ (kind : KernelRow.Tables) (weightScratch coeffScratch : List UInt16),
    weightScratch.length = k ∧ coeffScratch.length = k ∧
    ∀ words, (workspace weightScratch).bind (fun weights =>
      FieldCoefficients.compute tables (Codec.nativePoint target) (nodeWords ix) weights coeffScratch) =
      some words → ∀ col < dest.length / 2, KernelRow.accumulate kind ix (coefficient ix words)
        (fun j => KernelRow.readWord (source j) col) 0 = KernelRow.readWord dest col

private theorem kernelWrites {g : Shape} (cap : g.width ≤ 32)
    {k workspace ix source target dest} (write : RowWrites k workspace ix source target dest)
    (computed : ∀ w d : List UInt16, w.length = k → d.length = k → ∃ words,
      (workspace w).bind (fun weights =>
        FieldCoefficients.compute tables (Codec.nativePoint target) (nodeWords ix) weights d) = some words ∧
        words.map Word.mk = (nodeWords ix).map
          (FieldWeights.coefficient (nodeWords ix) (Codec.nativePoint target))) :
    KernelDecoder.RowWrites NativeField.interpretation (representation cap) ix source target dest := by
  obtain ⟨kind, w, d, ws, ds, wrote⟩ := write.observed
  obtain ⟨words, ran, meanings⟩ := computed w d ws ds
  refine ⟨⟨kind, coefficient ix words, ?_, wrote words ran⟩⟩
  intro j hj
  have found := coefficient_at (f := fun i =>
    FieldWeights.coefficient (nodeWords ix) (Codec.nativePoint target) (Codec.nativePoint i))
    (by simpa [nodeWords, List.map_map, Function.comp_def] using meanings) hj
  simpa [FieldWeights.coefficient, WeightWorkspace.inverseDenominator, representation,
    Codec.nativeRepresentation, nodeWords, List.map_map, Function.comp_def] using found

/-- Shape and copy observations plus the two sets of computed row writes. -/
structure Reconstruction (g : Shape) (slots : Slots) (out : WordRows) : Prop where
  lengthEq : ∀ s < g.stripes, ∀ i < g.width, (out s i).length = g.rowLen s
  copy : ∀ s < g.stripes, ∀ i ∈ Codec.selected g slots s, out s i = (slots s i).getD []
  data : ∀ s < g.stripes, ∀ i < g.k, i ∉ Codec.selected g slots s →
    RowWrites g.k (FieldWeights.selected g slots s) (Codec.selected g slots s) (fun j => (slots s j).getD []) i (out s i)
  parity : ∀ s < g.stripes, ∀ i < g.width, g.k ≤ i → i ∉ Codec.selected g slots s →
    RowWrites g.k FieldWeights.systematic (List.range g.k) (out s) i (out s i)

theorem Reconstruction.toKernel {g slots out} (h : Reconstruction g slots out)
    (cap : g.width ≤ 32) (layout : g.k ≤ g.width) (positive : 0 < g.k)
    (ready : Ready g.stripes g.width g.k slots) :
    KernelDecoder.Reconstruction NativeField.interpretation (representation cap) slots out := by
  refine ⟨h.lengthEq, h.copy, ?_, ?_⟩
  · intro s hs i hi absent
    exact kernelWrites cap (h.data s hs i hi absent)
      (FieldWeights.compute_selected tables_correct cap layout ready hs hi absent)
  · intro s hs i hi later absent
    exact kernelWrites cap (h.parity s hs i hi later absent)
      (FieldWeights.compute_parity tables_correct g.k i positive later (by omega))

private theorem ready_of_selected_sizes {g : Shape} {slots : Slots}
    (size : ∀ s < g.stripes, (Codec.selected g slots s).length = g.k) :
    Ready g.stripes g.width g.k slots := by
  intro s hs
  refine ⟨Codec.selected g slots s, (List.nodup_range.filter _).take, Nat.le_of_eq (size s hs).symm, ?_⟩
  intro i hi
  obtain ⟨bounded, held⟩ := List.mem_filter.mp (List.mem_of_mem_take hi)
  exact ⟨List.mem_range.mp bounded, held⟩

/-- Native control flow outside the field computation. Only successful reads,
shape and bytes, and the final return require decoder observations. -/
structure Driver (g : Shape) (p : Primitives) where
  rows : Slots → WordRows
  positive : 0 < g.k
  returned : ∀ slots out, p.decode g slots = some out →
    (∀ s < g.stripes, (Codec.selected g slots s).length = g.k) ∧ Reconstruction g slots out
  compute : ∀ slots, Ready g.stripes g.width g.k slots →
    (∀ s < g.stripes, ∀ i < g.width, ∀ bytes, slots s i = some bytes →
      bytes.length = g.rowLen s) → Reconstruction g slots (rows slots)
  finish : ∀ slots, Ready g.stripes g.width g.k slots →
    (∀ s < g.stripes, ∀ i < g.width, (rows slots s i).length = g.rowLen s) →
    (∀ s < g.stripes, ∀ i < g.width, ∀ bytes, slots s i = some bytes →
      bytes = rows slots s i) → p.decode g slots = some (rows slots)

private def Driver.toKernel {g p} (d : Driver g p) (cap : g.width ≤ 32) (layout : g.k ≤ g.width) :
    KernelDecoder.Driver NativeField.interpretation (representation cap) p where
  rows := d.rows
  returned slots out h :=
    let ⟨size, written⟩ := d.returned slots out h
    written.toKernel cap layout d.positive (ready_of_selected_sizes size)
  compute slots ready sizes := (d.compute slots ready sizes).toKernel cap layout d.positive ready
  finish := d.finish

/-- A successful return implies at least k distinct inputs in every stripe. -/
theorem ready_of_return {g p slots out} (d : Driver g p) (success : p.decode g slots = some out) :
    Ready g.stripes g.width g.k slots :=
  ready_of_selected_sizes (d.returned slots out success).1

/-- The returned rows are a degree-bounded RS16 codeword, even for a faulty author. -/
theorem returnedCodeword {g p slots out} (d : Driver g p) (cap : g.width ≤ 32)
    (layout : g.k ≤ g.width) (even : ∀ s < g.stripes, g.rowLen s % 2 = 0)
    (success : p.decode g slots = some out) :
    Codec.Encoded (representation cap) out :=
  KernelDecoder.returnedCodeword (d.toKernel cap layout) layout even (fun _ _ => rfl)
    (ready_of_return d success) success

/-- Any threshold set consistent with the original codeword recovers it. -/
theorem recovers {g p rows} (d : Driver g p) (cap : g.width ≤ 32)
    (encoded : Codec.Encoded (representation cap) rows) : Progress.Recovers p g rows :=
  Codec.recovers encoded (KernelDecoder.decoder (d.toKernel cap encoded.dataBound)
    encoded.dataBound (fun _ _ => rfl))

/-- With actual row and worker service, reconstruction via native field tables
and row kernels eventually delivers the exact originally encoded payload. -/
theorem eventuallyDelivered {g p src f h rows body schedule} (d : Driver g p) (cap : g.width ≤ 32)
    (prepared : Verified p src f h g) (parity : Nat) (width : g.width = g.k + parity)
    (original : Progress.Original p f h g rows body) (encoded : Codec.Encoded (representation cap) rows)
    (binding : Progress.RowBinding p g rows) (network : Progress.RowService p src f g schedule)
    (worker : NativeBroadcast.WorkerService p src f h g parity schedule) :
    ∃ t, ∀ u, t ≤ u → (Progress.run p src f h g schedule u).phase = .delivered body ∧
      Delivered p src f h g (Progress.run p src f h g schedule u).slots body :=
  KernelDecoder.eventuallyDelivered (d.toKernel cap encoded.dataBound) (fun _ _ => rfl)
    prepared parity width original encoded binding network worker

/-- Delivery by one receiver suffices even for a faulty author. Each fairly
served peer may receive a different sufficient subset of its committed rows. -/
theorem totalityAfterDelivery {g p src f h held body} (d : Driver g p) (cap : g.width ≤ 32)
    (first : Delivered p src f h g held body) (even : ∀ s < g.stripes, g.rowLen s % 2 = 0)
    (parity : Nat) (width : g.width = g.k + parity)
    (binding : ∀ s < g.stripes, ∀ i < g.width, ∀ row, RowMatches p f g s i row →
      ∀ bytes, p.rowHash bytes = p.rowHash row → bytes = row)
    {Peer : Type} (online : List Peer) (schedules : Peer → Nat → Progress.Turn)
    (network : ∀ peer ∈ online, Progress.RowService p src f g (schedules peer))
    (worker : ∀ peer ∈ online, NativeBroadcast.WorkerService p src f h g parity (schedules peer)) :
    ∃ cut, ∀ peer ∈ online, ∀ u, cut ≤ u →
      (Progress.run p src f h g (schedules peer) u).phase = .delivered body :=
  NativeBroadcast.totalityAfterDelivery first
    (KernelDecoder.decoder (d.toKernel cap (by omega)) (by omega) (fun _ _ => rfl))
    even parity width binding online schedules network worker

end Sumeragi.Availability.FieldDecoder
