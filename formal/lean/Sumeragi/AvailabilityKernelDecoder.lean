import Sumeragi.AvailabilityKernelRow
import Sumeragi.AvailabilityNativeBroadcast

/-! Connect the word written at each destination column to both reconstruction
passes. Backend row traversal, coefficient generation and decoder returns are
explicit observations of the implementation. -/
namespace Sumeragi.Availability.KernelDecoder

open Lean.Grind Interpolation

variable {F : Type u} [Field F] [DecidableEq F] {g : Shape}

/-- The kernel receives one coefficient per selected source row and uses the
same coefficients for every column. The destination bytes contain its word
result after accumulating from zero. -/
structure RowWrites (interp : KernelRow.Interpretation F) (r : Codec.Representation F g)
    (ix : List Nat) (source : Nat → Bytes) (target : Nat) (dest : Bytes) : Prop where
  written : ∃ (tables : KernelRow.Tables) (coefficient : Nat → UInt16),
    (∀ j ∈ ix, interp.embed (coefficient j) =
      (factors (ix.map r.point) (r.point target) * (r.point target - r.point j)⁻¹) *
      (factors ((ix.map r.point).erase (r.point j)) (r.point j))⁻¹) ∧
    ∀ col < dest.length / 2, KernelRow.accumulate tables ix coefficient
      (fun j => KernelRow.readWord (source j) col) 0 = KernelRow.readWord dest col

private theorem symbol_written {interp : KernelRow.Interpretation F} {r : Codec.Representation F g}
    {ix source target dest} (writes : RowWrites interp r ix source target dest)
    (pack : ∀ lo hi, interp.embed (Codec.packLE lo hi) = r.pack lo hi)
    (inside : ∀ j ∈ ix, j < g.width) (lengths : ∀ j ∈ ix, (source j).length = dest.length)
    (col : Nat) (hc : col < dest.length / 2) :
    Codec.symbol r dest col = Codec.combine r ix source col target := by
  obtain ⟨tables, coeff, coefficients, stored⟩ := writes.written
  have high : 2 * col + 1 < dest.length := by omega
  have low : 2 * col < dest.length := by omega
  obtain ⟨out, ran, value⟩ := KernelRow.combine_correct interp r tables ix source col target coeff
    inside (fun j hj => (lengths j hj) ▸ high) pack coefficients
  rw [stored col hc] at ran
  simp [KernelRow.readWord, List.getElem?_eq_getElem low, List.getElem?_eq_getElem high] at ran
  rw [← value, ← ran, pack]
  simp [Codec.symbol, List.getElem?_eq_getElem low, List.getElem?_eq_getElem high]

/-- Shape, copy and byte-write obligations for one native reconstruction. Each
missing systematic row reads the received basis. Each missing parity row reads
the completed systematic rows. -/
structure Reconstruction (interp : KernelRow.Interpretation F) (r : Codec.Representation F g)
    (slots : Slots) (out : WordRows) : Prop where
  lengthEq : ∀ s < g.stripes, ∀ i < g.width, (out s i).length = g.rowLen s
  copy : ∀ s < g.stripes, ∀ i ∈ Codec.selected g slots s, out s i = (slots s i).getD []
  data : ∀ s < g.stripes, ∀ i < g.k, i ∉ Codec.selected g slots s →
    RowWrites interp r (Codec.selected g slots s) (fun j => (slots s j).getD []) i (out s i)
  parity : ∀ s < g.stripes, ∀ i < g.width, g.k ≤ i → i ∉ Codec.selected g slots s →
    RowWrites interp r (List.range g.k) (out s) i (out s i)

/-- Both symbol equations of the decoder follow from the actual source and
destination byte words, including when a faulty author supplied the inputs. -/
theorem candidate {interp : KernelRow.Interpretation F} {r : Codec.Representation F g} {slots out}
    (hw : Reconstruction interp r slots out) (bound : g.k ≤ g.width)
    (pack : ∀ lo hi, interp.embed (Codec.packLE lo hi) = r.pack lo hi) :
    Codec.Candidate r slots out := by
  refine ⟨hw.lengthEq, hw.copy, ?_, ?_⟩
  · intro s hs i hi absent col hc
    have within (j) (hj : j ∈ Codec.selected g slots s) : j < g.width :=
      List.mem_range.mp (List.mem_filter.mp (List.mem_of_mem_take hj)).1
    have dest := hw.lengthEq s hs i (Nat.lt_of_lt_of_le hi bound)
    apply symbol_written (hw.data s hs i hi absent) pack within _ col (dest ▸ hc)
    intro j hj
    rw [← hw.copy s hs j hj, hw.lengthEq s hs j (within j hj), dest]
  · intro s hs i hi data absent col hc
    have within (j) (hj : j ∈ List.range g.k) := Nat.lt_of_lt_of_le (List.mem_range.mp hj) bound
    have dest := hw.lengthEq s hs i hi
    apply symbol_written (hw.parity s hs i hi data absent) pack within _ col (dest ▸ hc)
    intro j hj
    rw [hw.lengthEq s hs j (within j hj), dest]

/-- Native control-flow obligations outside the word calculation. The final
comparison accepts the produced rows when they agree with every offered row. -/
structure Driver (interp : KernelRow.Interpretation F) (r : Codec.Representation F g)
    (p : Primitives) where
  rows : Slots → WordRows
  returned : ∀ slots out, p.decode g slots = some out → Reconstruction interp r slots out
  compute : ∀ slots, Ready g.stripes g.width g.k slots →
    (∀ s < g.stripes, ∀ i < g.width, ∀ bytes, slots s i = some bytes →
      bytes.length = g.rowLen s) → Reconstruction interp r slots (rows slots)
  finish : ∀ slots, Ready g.stripes g.width g.k slots →
    (∀ s < g.stripes, ∀ i < g.width, (rows slots s i).length = g.rowLen s) →
    (∀ s < g.stripes, ∀ i < g.width, ∀ bytes, slots s i = some bytes →
      bytes = rows slots s i) → p.decode g slots = some (rows slots)

def decoder {interp : KernelRow.Interpretation F} {r : Codec.Representation F g} {p}
    (driver : Driver interp r p) (bound : g.k ≤ g.width)
    (pack : ∀ lo hi, interp.embed (Codec.packLE lo hi) = r.pack lo hi) : Codec.Decoder r p where
  candidate := driver.rows
  returned slots out ran := candidate (driver.returned slots out ran) bound pack
  compute slots ready lengths := candidate (driver.compute slots ready lengths) bound pack
  finish slots ready computed agreed := driver.finish slots ready computed.lengthEq agreed

/-- On a ready stripe layout, every successful reconstruction is a codeword
even when the received rows came from a faulty author. -/
theorem returnedCodeword {p slots out} {interp : KernelRow.Interpretation F}
    {r : Codec.Representation F g} (driver : Driver interp r p)
    (bound : g.k ≤ g.width) (even : ∀ s < g.stripes, g.rowLen s % 2 = 0)
    (pack : ∀ lo hi, interp.embed (Codec.packLE lo hi) = r.pack lo hi)
    (ready : Ready g.stripes g.width g.k slots) (success : p.decode g slots = some out) :
    Codec.Encoded r out :=
  Codec.decodedCodeword bound even ready (candidate (driver.returned slots out success) bound pack)

/-- A receiver with sufficient row service and funded native work eventually
delivers the original bytes. The two interpolation passes use the checked word
writes described above. -/
theorem eventuallyDelivered {p src f h rows body schedule} {interp : KernelRow.Interpretation F}
    {r : Codec.Representation F g} (driver : Driver interp r p)
    (pack : ∀ lo hi, interp.embed (Codec.packLE lo hi) = r.pack lo hi)
    (prepared : Verified p src f h g) (parity : Nat) (width : g.width = g.k + parity)
    (original : Progress.Original p f h g rows body) (encoded : Codec.Encoded r rows)
    (binding : Progress.RowBinding p g rows) (network : Progress.RowService p src f g schedule)
    (worker : NativeBroadcast.WorkerService p src f h g parity schedule) :
    ∃ t, ∀ u, t ≤ u → (Progress.run p src f h g schedule u).phase = .delivered body ∧
      Delivered p src f h g (Progress.run p src f h g schedule u).slots body :=
  NativeBroadcast.eventuallyDelivered prepared parity width original binding
    (Codec.recovers encoded (decoder driver encoded.dataBound pack)) network worker

end Sumeragi.Availability.KernelDecoder
