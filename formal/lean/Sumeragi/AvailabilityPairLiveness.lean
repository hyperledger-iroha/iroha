import Sumeragi.AvailabilityPairRecovery
import Sumeragi.AvailabilityLiveness

/-! Concrete erasure recovery for the two-data, one-parity geometry at the
temporal acquisition interface. The stripe decoder selects actual occupied slots.
The signed table, source, worker schedule and retained job use the general model. -/
namespace Sumeragi.Availability.PairRecovery

/-- Decode two complete systematic rows into aligned little-endian columns. -/
private def columns : Bytes → Bytes → Option (List (UInt16 × UInt16))
  | [], [] => some []
  | a :: b :: as, c :: d :: bs => do
    let tail ← columns as bs
    return (Codec.packLE a b, Codec.packLE c d) :: tail
  | _, _ => none

private theorem columns_wire (cs : List (UInt16 × UInt16)) :
    columns (wireRow Prod.fst cs) (wireRow Prod.snd cs) = some cs := by
  induction cs with
  | nil => rfl
  | cons c cs ih => simp [wireRow, columns, CompactPair.packBytes, ih]

/-- The original data and parity bytes for a family of encoded stripes. -/
def codeword (source : Nat → List (UInt16 × UInt16)) : WordRows := fun s i =>
  match i with
  | 0 => wireRow Prod.fst (source s)
  | 1 => wireRow Prod.snd (source s)
  | 2 => wireRow parity (source s)
  | _ => []

private def completePair (missing : Fin 3) (lo hi : Bytes) := do
  let (a, b) ← recoverData missing lo hi
  columns a b

private theorem complete_survivors (m : Fin 3) (cs : List (UInt16 × UInt16)) :
    completePair m (survivingRows m cs).1 (survivingRows m cs).2 = some cs := by
  simp [completePair, recoverData_correct, columns_wire]

private def decodeStripe (row : Nat → Option Bytes) :=
  match row 0, row 1, row 2 with
  | some a, some b, _ => completePair 2 a b
  | some a, none, some p => completePair 1 a p
  | none, some b, some p => completePair 0 b p
  | _, _, _ => none

private theorem stripe_exact {rows : Slots} {s : Nat} {source : Nat → List (UInt16 × UInt16)}
    (count : 2 ≤ Frontier.countRows 3 rows s)
    (held : ∀ i < 3, ∀ b, rows s i = some b → b = codeword source s i) :
    decodeStripe (rows s) = some (source s) := by
  cases a : rows s 0 <;> cases b : rows s 1 <;> cases p : rows s 2
  all_goals try {simp [Frontier.countRows, List.range_succ, a, b, p] at count}
  all_goals simp only [decodeStripe, a, b, p]
  all_goals first
    | rw [held 0 (by decide) _ a, held 1 (by decide) _ b]; exact complete_survivors 2 (source s)
    | rw [held 0 (by decide) _ a, held 2 (by decide) _ p]; exact complete_survivors 1 (source s)
    | rw [held 1 (by decide) _ b, held 2 (by decide) _ p]; exact complete_survivors 0 (source s)

/-- Decode every in-range stripe before returning the systematic and regenerated
parity coordinates. Bytes outside the authenticated geometry have no meaning. -/
def decode (g : Shape) (rows : Slots) : Option WordRows := do
  guard (g.width == 3 && g.k == 2)
  let result := fun s => decodeStripe (rows s)
  guard ((List.range g.stripes).all fun s => (result s).isSome)
  return codeword (fun s => (result s).getD [])

private theorem enough_of_stripe {rows : Slots} {s : Nat}
    (success : (decodeStripe (rows s)).isSome = true) : 2 ≤ Frontier.countRows 3 rows s := by
  cases a : rows s 0 <;> cases b : rows s 1 <;> cases c : rows s 2 <;>
    simp [decodeStripe, Frontier.countRows, List.range_succ, a, b, c] at *

/-- The concrete decoder cannot return a candidate while any stripe is below
threshold. This direction holds even for untrusted input bytes. -/
theorem ready_of_decode {g : Shape} {rows decoded} (returned : decode g rows = some decoded) :
    Ready g.stripes g.width g.k rows := by
  by_cases dims : (g.width == 3 && g.k == 2) = true
  · obtain ⟨width, k⟩ := Bool.and_eq_true_iff.mp dims
    by_cases allReady : ((List.range g.stripes).all fun s => (decodeStripe (rows s)).isSome) = true
    · apply Frontier.ready_iff_count.mpr
      intro s hs
      rw [beq_iff_eq.mp width, beq_iff_eq.mp k]
      exact enough_of_stripe (List.all_eq_true.mp allReady s (List.mem_range.mpr hs))
    · simp [decode, dims, allReady, guard] at returned
      contradiction
  · simp [decode, dims, guard] at returned
    contradiction

/-- Use the concrete decoder in the general receiver. The caller supplies authentication,
hashes and layout validation through the existing primitive interface. -/
def withDecoder (p : Primitives) : Primitives := {p with decode := decode}

/-- Any consistent threshold set reconstructs every committed coordinate.
The two surviving coordinates can differ between stripes. -/
theorem recovers {p : Primitives} {g : Shape} (width : g.width = 3) (k : g.k = 2)
    (source : Nat → List (UInt16 × UInt16)) :
    Progress.Recovers (withDecoder p) g (codeword source) := by
  intro rows ready consistent
  have exactAt (s : Nat) (hs : s < g.stripes) : decodeStripe (rows s) = some (source s) :=
    stripe_exact (by simpa [width, k] using (Frontier.ready_iff_count.mp ready s hs))
      (by simpa [width] using (consistent s hs))
  have allReady : ((List.range g.stripes).all fun s => (decodeStripe (rows s)).isSome) = true := by
    apply List.all_eq_true.mpr
    intro s mem
    simp [exactAt s (List.mem_range.mp mem)]
  refine ⟨codeword (fun s => (decodeStripe (rows s)).getD []), ?_, ?_⟩
  · simp [withDecoder, decode, width, k, allReady, guard]
  · intro s hs i _
    simp only [codeword, exactAt s hs, Option.getD_some]

/-- Under row binding and fair row/worker service, every ready two-data,
one-parity acquisition eventually issues and retains the original payload. -/
theorem eventuallyDelivered {p : Primitives} {g : Shape} {src f h body schedule}
    (width : g.width = 3) (k : g.k = 2)
    (source : Nat → List (UInt16 × UInt16)) (prepared : Verified (withDecoder p) src f h g)
    (original : Progress.Original (withDecoder p) f h g (codeword source) body)
    (binding : Progress.RowBinding (withDecoder p) g (codeword source))
    (network : Progress.RowService (withDecoder p) src f g schedule)
    (worker : Progress.RunnableService (withDecoder p) src f h g schedule) :
    ∃ t, ∀ u, t ≤ u →
      (Progress.run (withDecoder p) src f h g schedule u).phase = .delivered body ∧
      Delivered (withDecoder p) src f h g (Progress.run (withDecoder p) src f h g schedule u).slots body :=
  Progress.eventuallyDeliveredWhileRunnable prepared original binding
    (recovers width k source) network worker

/-- Even for a faulty author, a successful return is a systematic encoding of
some sequence of columns. The receiver checks all its coordinates against the
signed table before the delivery event. -/
private theorem returned_codeword {g rows decoded} (returned : decode g rows = some decoded) :
    ∃ source, decoded = codeword source := by
  unfold decode at returned
  obtain ⟨_, _, rest⟩ := Option.bind_eq_some_iff.mp returned
  obtain ⟨_, _, result⟩ := Option.bind_eq_some_iff.mp rest
  exact ⟨_, (Option.some.inj result).symm⟩

/-- After one receiver delivers, all fairly served receivers of that same
broadcast eventually deliver those bytes, even if the author was faulty. -/
theorem totalityAfterDelivery {p : Primitives} {g : Shape} {src f h slots body}
    (width : g.width = 3) (k : g.k = 2)
    (first : Delivered (withDecoder p) src f h g slots body)
    (binding : ∀ s < g.stripes, ∀ i < g.width, ∀ row, RowMatches (withDecoder p) f g s i row →
      ∀ bytes, p.rowHash bytes = p.rowHash row → bytes = row)
    {Peer : Type} (online : List Peer) (schedules : Peer → Nat → Progress.Turn)
    (network : ∀ peer ∈ online, Progress.RowService (withDecoder p) src f g (schedules peer))
    (worker : ∀ peer ∈ online, Progress.RunnableService (withDecoder p) src f h g (schedules peer)) :
    ∃ cut, ∀ peer ∈ online, ∀ u, cut ≤ u →
      (Progress.run (withDecoder p) src f h g (schedules peer) u).phase = .delivered body := by
  obtain ⟨rows, returned, checks, systematic, padding, len, hash⟩ := first.verified
  obtain ⟨source, rfl⟩ := returned_codeword returned
  have original : Progress.Original (withDecoder p) f h g (codeword source) body :=
    ⟨fun s hs i hi => (checks s hs i hi).1, systematic, padding, len, hash⟩
  exact Progress.allEventuallyDeliveredWhileRunnable online schedules first.manifest original
    (fun s hs i hi => binding s hs i hi _ (original.matchesRow s hs i hi))
    (recovers width k source) network worker

end Sumeragi.Availability.PairRecovery
