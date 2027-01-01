import Sumeragi.AvailabilitySafety
import Sumeragi.AvailabilityReturnRules

/-! The compact decoder checks received rows, copies the requested systematic
bytes and rejects nonzero padding. Before releasing that result, manifest custody
checks every signed commitment over the same reconstructed codeword. We combine
these checks into one predicate on the reconstructed row slices. A partial write
or a failed commitment check cannot yield a successful result. -/
namespace Sumeragi.Availability.DecoderReturn

private def stripeData (g : Shape) (rows : WordRows) (s : Nat) : Bytes :=
  (List.range g.k).flatMap (rows s)

private theorem stripeData_length {g : Shape} {rows : WordRows} {s : Nat}
    (sizes : ∀ i < g.k, (rows s i).length = g.rowLen s) :
    (stripeData g rows s).length = g.k * g.rowLen s := by
  have prefixSize (k : Nat) (bound : k ≤ g.k) :
      ((List.range k).flatMap (rows s)).length = k * g.rowLen s := by
    induction k with
    | zero => simp
    | succ k ih =>
      rw [List.range_succ, List.flatMap_append]
      simp [ih (by omega), sizes k (by omega), Nat.succ_mul]
  exact prefixSize g.k (by omega)

/-- The running payload offset equals the Rust product even for the compact final
stripe. Each prior stripe contains exactly k full systematic rows. -/
theorem payload_offset {g : Shape} {rows : WordRows} {s : Nat} (inside : s < g.stripes)
    (sizes : ∀ t < g.stripes, ∀ i < g.k, (rows t i).length = g.rowLen t) :
    ((List.range s).flatMap (stripeData g rows)).length = s * g.k * g.maximumRow := by
  induction s with
  | zero => simp
  | succ s ih =>
    rw [List.range_succ, List.flatMap_append]
    simp only [List.length_append, List.flatMap_cons, List.flatMap_nil, List.append_nil]
    rw [ih (by omega), stripeData_length (sizes s (by omega))]
    simp [Shape.rowLen, show s + 1 ≠ g.stripes by omega, Nat.succ_mul, Nat.add_mul]

private def checkStripe (p : Primitives) (f : Frame) (g : Shape)
    (slots : Slots) (rows : WordRows) (s : Nat) : Bool :=
  (List.range g.width).all fun i =>
    let row := rows s i
    !ReturnRules.rejectRow ((slots s i).map (· == row))
      ((row.length == g.rowLen s) && (f.hashes[s * g.width + i]? == some (p.rowHash row)))

private theorem checkStripe_iff {p f g slots rows s} :
    checkStripe p f g slots rows s = true ↔ ∀ i < g.width,
      RowMatches p f g s i (rows s i) ∧ ∀ r, slots s i = some r → r = rows s i := by
  unfold checkStripe
  simp only [List.all_eq_true, List.mem_range]
  apply forall_congr'; intro i
  apply forall_congr'; intro _
  cases hs : slots s i <;> simp [ReturnRules.rejectRow, RowMatches, and_comm]

/-- Process stripes in order. Each stripe consumes at most the remaining payload
length. Empty input succeeds only if all requested bytes were copied. -/
private def visit (accepted : Nat → Bool) (data : Nat → Bytes) :
    List Nat → Nat → Option Bytes
  | [], n => if n = 0 then some [] else none
  | s :: rest, n =>
    let bytes := data s
    if accepted s && (bytes.drop n).all (fun b => !ReturnRules.rejectPadding b) then
      (visit accepted data rest (n - bytes.length)).map (bytes.take n ++ ·)
    else none

private theorem padding_iff (b : UInt8) : (!ReturnRules.rejectPadding b) = true ↔ b = 0 := by
  simp [ReturnRules.rejectPadding]

private theorem visit_iff (accepted : Nat → Bool) (data : Nat → Bytes)
    (stripes : List Nat) (n : Nat) (body : Bytes) :
    visit accepted data stripes n = some body ↔
      (∀ s ∈ stripes, accepted s = true) ∧
      n ≤ (stripes.flatMap data).length ∧
      body = (stripes.flatMap data).take n ∧
      ∀ byte ∈ (stripes.flatMap data).drop n, byte = 0 := by
  induction stripes generalizing n body with
  | nil =>
    cases n <;> simp [visit] <;> exact eq_comm
  | cons s rest ih =>
    simp only [visit, List.flatMap_cons, List.length_append, List.take_append, List.drop_append,
      List.mem_append, List.mem_cons, forall_eq_or_imp]
    split
    next pass =>
      obtain ⟨headOk, zeros⟩ := Bool.and_eq_true_iff.mp pass
      simp only [List.all_eq_true, padding_iff] at zeros
      constructor
      · intro h
        obtain ⟨tail, returned, rfl⟩ := Option.map_eq_some_iff.mp h
        obtain ⟨tailOk, lengthOk, rfl, tailZeros⟩ := (ih _ _).mp returned
        exact ⟨⟨headOk, tailOk⟩, by omega, rfl, fun b mem => mem.elim (zeros b) (tailZeros b)⟩
      · rintro ⟨⟨_, tailOk⟩, lengthOk, rfl, allZeros⟩
        exact Option.map_eq_some_iff.mpr ⟨_, (ih _ _).mpr
          ⟨tailOk, by omega, rfl, fun b hb => allZeros b (.inr hb)⟩, rfl⟩
    next fail =>
      constructor
      · intro h; contradiction
      · rintro ⟨⟨headOk, _⟩, _, _, allZeros⟩
        exact (fail (Bool.and_eq_true_iff.mpr ⟨headOk, List.all_eq_true.mpr
          (fun b hb => (padding_iff b).mpr (allZeros b (.inl hb)))⟩)).elim

/-- Combine decoding and manifest row checks on one fixed row view. Return the
exact bytes copied from all checked systematic stripes. -/
def finish (p : Primitives) (f : Frame) (g : Shape) (slots : Slots)
    (rows : WordRows) (length : Nat) : Option Bytes :=
  visit (checkStripe p f g slots rows) (stripeData g rows) (List.range g.stripes) length

/-- Success is equivalent to accepting every signed commitment and every received
row, copying exactly the requested length, and discarding only zero padding. -/
theorem finish_iff {p f g slots rows n body} :
    finish p f g slots rows n = some body ↔
      (∀ s < g.stripes, ∀ i < g.width, RowMatches p f g s i (rows s i) ∧
        ∀ r, slots s i = some r → r = rows s i) ∧
      n ≤ (dataBytes g rows).length ∧ body = (dataBytes g rows).take n ∧
      ∀ byte ∈ (dataBytes g rows).drop n, byte = 0 := by
  unfold finish
  rw [visit_iff]
  simp only [List.mem_range, checkStripe_iff]
  rfl

/-- With the decoder's row result fixed, the per-stripe return plus the caller's
payload hash comparison is exactly the DA custody output predicate. -/
theorem validOutput_iff {p f h g slots rows body} (decoded : p.decode g slots = some rows) :
    ValidOutput p f h g slots body ↔
      finish p f g slots rows h.payloadLen = some body ∧ p.payloadHash body = h.payloadHash := by
  rw [finish_iff]
  constructor
  · rintro ⟨other, returned, checks, copied, zeros, size, digest⟩
    obtain rfl := Option.some.inj (decoded.symm.trans returned)
    have lengthEq := congrArg List.length copied
    simp only [List.length_take] at lengthEq
    exact ⟨⟨checks, by omega, copied, zeros⟩, digest⟩
  · rintro ⟨⟨checks, size, copied, zeros⟩, digest⟩
    exact ⟨rows, decoded, checks, copied, zeros, by simp [copied, Nat.min_eq_left size], digest⟩

end Sumeragi.Availability.DecoderReturn
