import Sumeragi.AvailabilityFieldDecoder
import Sumeragi.AvailabilityScalarWrites
import Sumeragi.AvailabilityRowSlices

/-! Assemble the compact two-pass decoder from the selected native weights, computed
coefficient words, row copies and actual scalar destination bytes. The payload checksum
and padding are checked after reconstruction of the candidate. -/
namespace Sumeragi.Availability.ScalarDecoder

open FieldDecoder (tables nodeWords coefficient)

/-- Geometry accepted by the compact DA scalar kernel. -/
structure Layout (g : Shape) : Prop where
  positive : 0 < g.k
  dataBound : g.k ≤ g.width
  dataCap : g.k ≤ ScalarRules.maxDataShards
  cap : g.width ≤ 32
  even : ∀ s < g.stripes, g.rowLen s % 2 = 0

/-- Row kernel shared by the portable, NEON and AVX2 backend models. -/
abbrev Kernel := List Nat → (Nat → UInt16) → (Nat → Bytes) → Bytes → Option Bytes

noncomputable def interpolateWith (kernel : Kernel) (k : Nat) (workspace : List UInt16 → Option (List UInt16))
    (ix : List Nat) (src : Nat → Bytes) (target len : Nat) : Bytes :=
  let scratch := List.replicate k 0
  (do
    let weights ← workspace scratch
    let words ← FieldCoefficients.compute tables (Codec.nativePoint target) (nodeWords ix) weights scratch
    kernel ix (coefficient ix words) src (List.replicate len 0)).getD []

private noncomputable abbrev interpolate := interpolateWith ScalarWrites.combine

theorem interpolate_ok {k len workspace ix src target}
    (computed : ∃ words, (workspace (List.replicate k 0)).bind (fun weights =>
      FieldCoefficients.compute tables (Codec.nativePoint target) (nodeWords ix) weights (List.replicate k 0)) =
        some words)
    (cap : ix.length ≤ ScalarRules.maxDataShards) (even : len % 2 = 0)
    (size : ∀ j ∈ ix, (src j).length = len) :
    let out := interpolate k workspace ix src target len
    out.length = len ∧ FieldDecoder.RowWrites k workspace ix src target out := by
  obtain ⟨words, made⟩ := computed
  obtain ⟨out, ran, lengthEq, writes⟩ := ScalarWrites.combine_writes ix (coefficient ix words)
    src (List.replicate len 0) cap (by simpa) (fun j hj _ => by simpa using size j hj)
  have eq : interpolate k workspace ix src target len = out := by
    obtain ⟨weights, init, coeff⟩ := Option.bind_eq_some_iff.mp made
    simp [interpolate, interpolateWith, init, coeff, ran]
  dsimp only
  rw [eq]
  refine ⟨by simpa using lengthEq, ⟨ScalarWrites.kind len, List.replicate k 0, List.replicate k 0,
    List.length_replicate, List.length_replicate, ?_⟩⟩
  intro ws returned
  obtain rfl := Option.some.inj (made.symm.trans returned)
  simpa using writes

private def observed (slots : Slots) (s j : Nat) : Bytes := (slots s j).getD []

private noncomputable def dataRowWith (kernel : Kernel) (g : Shape) (slots : Slots) (s i : Nat) : Bytes :=
  if i ∈ Codec.selected g slots s then observed slots s i else
    interpolateWith kernel g.k (FieldWeights.selected g slots s) (Codec.selected g slots s) (observed slots s) i (g.rowLen s)

private noncomputable abbrev dataRow := dataRowWith ScalarWrites.combine

/-- Each selected row is copied. Parity regeneration consumes the systematic
output of the first pass, including every recovered systematic row. -/
noncomputable def rowsWith (kernel : Kernel) (g : Shape) (slots : Slots) (s i : Nat) : Bytes :=
  if i < g.k then dataRowWith kernel g slots s i
  else if i ∈ Codec.selected g slots s then observed slots s i
  else interpolateWith kernel g.k FieldWeights.systematic (List.range g.k) (dataRowWith kernel g slots s) i (g.rowLen s)

noncomputable abbrev rows := rowsWith ScalarWrites.combine

def Sized (g : Shape) (slots : Slots) : Prop :=
  ∀ s < g.stripes, ∀ i < g.width, ∀ row, slots s i = some row → row.length = g.rowLen s

private theorem basis_width {g slots s} (ready : Ready g.stripes g.width g.k slots)
    (sizes : Sized g slots) (hs : s < g.stripes) {j} (hj : j ∈ Codec.selected g slots s) :
    (observed slots s j).length = g.rowLen s := by
  obtain ⟨bound, present⟩ := (Codec.basisFacts ready hs).2.2 j hj
  obtain ⟨r, read⟩ := Option.isSome_iff_exists.mp present
  simpa [observed, read] using sizes s hs j bound r read

private theorem missing_data {g slots s i} (layout : Layout g) (ready : Ready g.stripes g.width g.k slots)
    (sizes : Sized g slots) (hs : s < g.stripes) (hi : i < g.k) (absent : i ∉ Codec.selected g slots s) :
    (dataRow g slots s i).length = g.rowLen s ∧ FieldDecoder.RowWrites g.k
      (FieldWeights.selected g slots s) (Codec.selected g slots s) (observed slots s) i (dataRow g slots s i) := by
  simp only [dataRow, dataRowWith, if_neg absent]
  apply interpolate_ok
  · obtain ⟨w, made, _⟩ := FieldWeights.compute_selected FieldDecoder.tables_correct layout.cap layout.dataBound
      ready hs hi absent _ _ List.length_replicate List.length_replicate
    exact ⟨w, made⟩
  · rw [(Codec.basisFacts ready hs).1]; exact layout.dataCap
  · exact layout.even s hs
  · exact fun _ hj => basis_width ready sizes hs hj

private theorem data_size {g slots s i} (layout : Layout g) (ready : Ready g.stripes g.width g.k slots)
    (sizes : Sized g slots) (hs : s < g.stripes) (hi : i < g.k) :
    (dataRow g slots s i).length = g.rowLen s := by
  by_cases member : i ∈ Codec.selected g slots s
  · simpa [dataRow, dataRowWith, member] using basis_width ready sizes hs member
  · exact (missing_data layout ready sizes hs hi member).1

theorem agree_samples (ix : List Nat) (c : Nat → UInt16) (src dst : Nat → Bytes)
    (within : ∀ i ∈ ix, src i = dst i) (kind : KernelRow.Tables) (col : Nat) (acc : UInt16) :
    KernelRow.accumulate kind ix c (fun i => KernelRow.readWord (src i) col) acc =
      KernelRow.accumulate kind ix c (fun i => KernelRow.readWord (dst i) col) acc := by
  induction ix generalizing acc with
  | nil => rfl
  | cons i rest ih =>
    simp only [KernelRow.accumulate, List.foldlM_cons]
    rw [within i (.head _)]
    apply congrArg
    funext a
    exact ih (fun j hj => within j (.tail _ hj)) a

private theorem missing_parity {g slots s i} (layout : Layout g) (ready : Ready g.stripes g.width g.k slots)
    (sizes : Sized g slots) (hs : s < g.stripes) (hi : i < g.width) (later : g.k ≤ i)
    (absent : i ∉ Codec.selected g slots s) :
    (rows g slots s i).length = g.rowLen s ∧
      FieldDecoder.RowWrites g.k FieldWeights.systematic (List.range g.k) (rows g slots s) i (rows g slots s i) := by
  let src := dataRow g slots s
  obtain ⟨words, ran, _⟩ := FieldWeights.compute_parity FieldDecoder.tables_correct g.k i layout.positive
    later (Nat.lt_trans hi (by have := layout.cap; omega)) _ _ List.length_replicate List.length_replicate
  have output := interpolate_ok (src := src) (len := g.rowLen s) ⟨words, ran⟩
    (by simpa using layout.dataCap) (layout.even s hs)
    (fun j hj => data_size layout ready sizes hs (List.mem_range.mp hj))
  have eq : rows g slots s i = interpolate g.k FieldWeights.systematic (List.range g.k) src i (g.rowLen s) := by
    simp [rows, rowsWith, Nat.not_lt.mpr later, absent, src]
  rw [eq]
  obtain ⟨kind, w, d, ws, ds, writes⟩ := output.2
  refine ⟨output.1, ⟨kind, w, d, ws, ds, ?_⟩⟩
  intro got made col hc
  rw [← writes got made col hc]
  exact agree_samples _ _ _ _ (fun j mem => by simp [rows, rowsWith, List.mem_range.mp mem, src]) kind col 0

theorem reconstruction {g slots} (layout : Layout g) (ready : Ready g.stripes g.width g.k slots)
    (sizes : Sized g slots) : FieldDecoder.Reconstruction g slots (rows g slots) := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro s hs i hi
    by_cases data : i < g.k
    · simpa [rows, rowsWith, data] using data_size layout ready sizes hs data
    · by_cases member : i ∈ Codec.selected g slots s
      · simpa [rows, rowsWith, data, member] using basis_width ready sizes hs member
      · exact (missing_parity layout ready sizes hs hi (by omega) member).1
  · intro s hs i member
    simp [rows, rowsWith, dataRowWith, member, observed]
  · intro s hs i hi absent
    simpa [rows, rowsWith, hi, observed] using (missing_data layout ready sizes hs hi absent).2
  · intro s hs i hi later absent
    exact (missing_parity layout ready sizes hs hi later absent).2


/-- Semantic decoder of the scalar implementation on funded buffers. All accepted
input rows pass the width checks performed during basis selection. -/
noncomputable def decodeWith (kernel : Kernel) (g : Shape) (slots : Slots) : Option WordRows := by
  classical
  exact if Ready g.stripes g.width g.k slots ∧ Sized g slots then some (rowsWith kernel g slots) else none

noncomputable abbrev decode := decodeWith ScalarWrites.combine

/-- The other primitives, including signature verification and hashing, come from
the protocol. The complete two-pass scalar candidate is fixed here. -/
noncomputable def primitives (p : Primitives) : Primitives := {p with decode := decode}

noncomputable def driver (p : Primitives) {g : Shape} (layout : Layout g) :
    FieldDecoder.Driver g (primitives p) where
  rows := rows g
  positive := layout.positive
  returned := by
    intro slots out success
    change decode g slots = some out at success
    unfold decode decodeWith at success
    split at success
    next accepted =>
      obtain rfl := Option.some.inj success
      exact ⟨fun s hs => (Codec.basisFacts accepted.1 hs).1, reconstruction layout accepted.1 accepted.2⟩
    next => contradiction
  compute slots ready sizes := reconstruction layout ready sizes
  finish := by
    intro slots ready lengths agree
    have sized : Sized g slots := fun s hs i hi row present =>
      (congrArg List.length (agree s hs i hi row present)).trans (lengths s hs i hi)
    simp [primitives, decode, decodeWith, ready, sized]

/-- Run the modeled scalar passes and the source-derived final checks on their
actual output. The caller checks the hash of the payload copied by the stripe visitor. -/
noncomputable def checkedWith (kernel : Kernel) (p : Primitives) (f : Frame) (h : Header) (g : Shape) (slots : Slots) :
    Option Bytes := do
  let candidate ← decodeWith kernel g slots
  let body ← DecoderReturn.finish p f g slots candidate h.payloadLen
  if p.payloadHash body = h.payloadHash then some body else none

noncomputable abbrev checked := checkedWith ScalarWrites.combine

theorem checked_iff {p f h g slots body} :
    checked p f h g slots = some body ↔ ValidOutput (primitives p) f h g slots body := by
  cases ran : decode g slots with
  | none =>
    constructor
    · simp [checked, checkedWith, ran]
    · rintro ⟨other, candidate, _⟩
      change decode g slots = some other at candidate
      simp [ran] at candidate
  | some result =>
    have output : (primitives p).decode g slots = some result := ran
    rw [DecoderReturn.validOutput_iff output]
    change _ ↔ DecoderReturn.finish p f g slots result h.payloadLen = some body ∧ _
    cases finished : DecoderReturn.finish p f g slots result h.payloadLen with
    | none => simp [checked, checkedWith, ran, finished]
    | some bytes =>
      by_cases hash : p.payloadHash bytes = h.payloadHash <;>
        simp [checked, checkedWith, primitives, ran, finished, hash] <;> grind

/-- For this decoder the successful arithmetic and byte writes imply a codeword. -/
theorem returned_codeword (p : Primitives) {g slots out} (layout : Layout g) (success : decode g slots = some out) :
    Codec.Encoded (FieldDecoder.representation layout.cap) out :=
  FieldDecoder.returnedCodeword (driver p layout) layout.cap layout.dataBound layout.even success

/-- At a sufficiently served receiver the complete two-pass scalar decoder
delivers the original bytes. No row-write or decoder-return premise is needed. -/
theorem eventual_delivery {p g src f h originalRows body schedule} (layout : Layout g)
    (prepared : Verified (primitives p) src f h g) (m : Nat) (width : g.width = g.k + m)
    (original : Progress.Original (primitives p) f h g originalRows body)
    (encoded : Codec.Encoded (FieldDecoder.representation layout.cap) originalRows)
    (binding : Progress.RowBinding (primitives p) g originalRows)
    (network : Progress.RowService (primitives p) src f g schedule)
    (worker : NativeBroadcast.WorkerService (primitives p) src f h g m schedule) :
    ∃ t, ∀ u, t ≤ u → (Progress.run (primitives p) src f h g schedule u).phase = .delivered body ∧
      Delivered (primitives p) src f h g (Progress.run (primitives p) src f h g schedule u).slots body :=
  FieldDecoder.eventuallyDelivered (driver p layout) layout.cap prepared m width original encoded binding network worker

/-- A funded attempt immediately before the last row cannot return a payload.
Once that row passes admission on the same acquisition, the checked scalar
decoder returns the original bytes on its next funded attempt. -/
theorem last_row_recovery {p g src f h hist held c originalRows body} (layout : Layout g)
    (acquired : Acquired (primitives p) src f h g hist held)
    (last : Admits (primitives p) src f g c) (fresh : held c.stripe c.index = none)
    (deficit : Frontier.countRows g.width held c.stripe + 1 = g.k)
    (others : ∀ s < g.stripes, s ≠ c.stripe → g.k ≤ Frontier.countRows g.width held s)
    (original : Progress.Original (primitives p) f h g originalRows body)
    (encoded : Codec.Encoded (FieldDecoder.representation layout.cap) originalRows)
    (binding : Progress.RowBinding (primitives p) g originalRows) :
    checked p f h g held = none ∧ checked p f h g (putRow held c.stripe c.index c.bytes) = some body := by
  obtain ⟨short, enough⟩ := Frontier.last_row c.bytes last.stripeBound last.indexBound fresh deficit others
  refine ⟨by simp [checked, checkedWith, decodeWith, short], checked_iff.mpr ?_⟩
  exact (Progress.checkedSound (Progress.decodeOriginal (.push acquired last fresh) enough original binding
    (FieldDecoder.recovers (driver p layout) layout.cap encoded))).2

/-- One checked delivery binds the payload even for a faulty author. Receivers
may then finish with different sufficient subsets of the original signed rows. -/
theorem totality {g p src f h held body} (layout : Layout g)
    (first : Delivered (primitives p) src f h g held body) (m : Nat) (width : g.width = g.k + m)
    (binding : ∀ s < g.stripes, ∀ i < g.width, ∀ row, RowMatches (primitives p) f g s i row →
      ∀ bytes, p.rowHash bytes = p.rowHash row → bytes = row)
    {Peer : Type} (online : List Peer) (schedules : Peer → Nat → Progress.Turn)
    (network : ∀ peer ∈ online, Progress.RowService (primitives p) src f g (schedules peer))
    (worker : ∀ peer ∈ online, NativeBroadcast.WorkerService (primitives p) src f h g m (schedules peer)) :
    ∃ cut, ∀ peer ∈ online, ∀ u, cut ≤ u →
      (Progress.run (primitives p) src f h g (schedules peer) u).phase = .delivered body :=
  FieldDecoder.totalityAfterDelivery (driver p layout) layout.cap first layout.even m width binding
    online schedules network worker

end Sumeragi.Availability.ScalarDecoder
