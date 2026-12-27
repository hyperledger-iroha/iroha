import Sumeragi.AvailabilityReturn

/-! Byte ranges used by the compact RS16 decoder. Full stripes and the terminal
stripe share the maximum-row stride for their starting address. Rows inside the
terminal stripe use the shorter terminal stride. -/
namespace Sumeragi.Availability.RowSlices

def stripeStart (g : Shape) (s : Nat) := s * g.width * g.maximumRow

def encodedBytes (g : Shape) := ((g.stripes - 1) * g.maximumRow + g.terminalRow) * g.width

/-- The byte slice at a native flat chunk index. -/
def chunk (g : Shape) (buf : Bytes) (index : Nat) : Option Bytes := do
  guard (index < g.stripes * g.width)
  let s := index / g.width
  let len := g.rowLen s
  return (buf.drop (stripeStart g s + index % g.width * len)).take len

/-- The row view used to interpret the output of each reconstruction pass. -/
def rows (g : Shape) (buf : Bytes) : WordRows := fun s i =>
  (buf.drop (stripeStart g s + i * g.rowLen s)).take (g.rowLen s)

theorem chunk_at {g : Shape} (buf : Bytes) {s i : Nat} (hs : s < g.stripes) (hi : i < g.width) :
    chunk g buf (s * g.width + i) = some (rows g buf s i) := by
  have bound := Nat.mul_le_mul_right g.width (show s + 1 ≤ g.stripes by omega)
  rw [Nat.succ_mul] at bound
  have hdiv : (s * g.width + i) / g.width = s := by
    rw [Nat.add_comm, Nat.add_mul_div_right _ _ (by omega), Nat.div_eq_of_lt hi, Nat.zero_add]
  simp [chunk, guard, rows, show s * g.width + i < g.stripes * g.width by omega, hdiv, Nat.mul_add_mod_of_lt hi]

private theorem stripe_fits {g : Shape} {s : Nat} (inside : s < g.stripes) :
    stripeStart g s + g.width * g.rowLen s ≤ encodedBytes g := by
  have eq : (s + 1) * g.width * g.maximumRow =
      s * g.width * g.maximumRow + g.width * g.maximumRow := by rw [Nat.succ_mul, Nat.add_mul]
  have last : (g.stripes - 1) * g.maximumRow * g.width =
      (g.stripes - 1) * g.width * g.maximumRow := Nat.mul_right_comm _ _ _
  rw [encodedBytes, Nat.add_mul, last, Nat.mul_comm g.terminalRow, stripeStart]
  by_cases h : s + 1 = g.stripes
  · simp [Shape.rowLen, h, show g.stripes - 1 = s by omega]
  · have bound := Nat.mul_le_mul_right g.maximumRow
        (Nat.mul_le_mul_right g.width (show s + 1 ≤ g.stripes - 1 by omega))
    rw [eq] at bound
    simp only [Shape.rowLen, if_neg h]
    omega

theorem row_bounds {g : Shape} {s i : Nat} (hs : s < g.stripes) (hi : i < g.width) :
    stripeStart g s + i * g.rowLen s + g.rowLen s ≤ encodedBytes g := by
  have row := Nat.mul_le_mul_right (g.rowLen s) (show i + 1 ≤ g.width by omega)
  rw [Nat.succ_mul] at row
  have stripe := stripe_fits hs
  omega

theorem row_length {g : Shape} {buf : Bytes} (size : buf.length = encodedBytes g)
    {s i : Nat} (hs : s < g.stripes) (hi : i < g.width) :
    (rows g buf s i).length = g.rowLen s := by
  have fits := row_bounds hs hi
  simp [rows, size, Nat.min_eq_left (show g.rowLen s ≤ encodedBytes g -
    (stripeStart g s + i * g.rowLen s) by omega)]

/-- A systematic data slice of any stripe is exactly the concatenation of its
first k row views. This also handles short terminal rows and the full-stripe case. -/
theorem data_slice (g : Shape) (buf : Bytes) (s k : Nat) :
    (buf.drop (stripeStart g s)).take (k * g.rowLen s) =
      (List.range k).flatMap (rows g buf s) := by
  induction k with
  | zero => simp
  | succ k ih =>
    rw [Nat.succ_mul, List.take_add, ih, List.range_succ, List.flatMap_append]
    simp [rows]

/-- Running the return checks directly on a single flat buffer yields exactly
the DA output predicate for the decoder's resulting row view. -/
theorem valid_flat_return {p f h g slots buf body}
    (decoded : p.decode g slots = some (rows g buf)) :
    ValidOutput p f h g slots body ↔
      DecoderReturn.finish p f g slots (rows g buf) h.payloadLen = some body ∧
        p.payloadHash body = h.payloadHash :=
  DecoderReturn.validOutput_iff decoded

end Sumeragi.Availability.RowSlices
