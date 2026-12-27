import Sumeragi.AvailabilityBackend
import Sumeragi.AvailabilityCustody
import Sumeragi.AvailabilityEncoderRules
import Sumeragi.AvailabilityWorkPartition

/-! Compact producer on validated, funded geometry. The Rust copy and fill
pack each stripe. A prepared coefficient row combines the k systematic rows
into each parity destination on the selected backend. -/
namespace Sumeragi.Availability.Encoder

open EncoderRules (offset remaining dataSize dataRowOffset stripeData)

def stripe (g : Shape) (body : Bytes) (s : Nat) : Bytes :=
  let start := offset s g.k g.maximumRow
  stripeData body start (dataSize g.k (g.rowLen s)) (remaining body.length start g.k (g.rowLen s))

def dataRow (g : Shape) (body : Bytes) (s i : Nat) : Bytes :=
  ((stripe g body s).drop (dataRowOffset i (g.rowLen s))).take (g.rowLen s)

private theorem stripe_length (g : Shape) (body : Bytes) (s : Nat) :
    (stripe g body s).length = g.k * g.rowLen s := by
  simp [stripe, stripeData, dataSize, remaining]
  omega

private theorem row_length {g : Shape} (body : Bytes) (s : Nat) {i : Nat} (hi : i < g.k) :
    (dataRow g body s i).length = g.rowLen s := by
  have bound := Nat.mul_le_mul_right (g.rowLen s) hi
  rw [Nat.succ_mul] at bound
  simp only [dataRow, dataRowOffset, List.length_take, List.length_drop, stripe_length]
  omega

private theorem concat_data (g : Shape) (body : Bytes) (s : Nat) :
    (List.range g.k).flatMap (dataRow g body s) = stripe g body s := by
  have dataPrefix (i : Nat) : (List.range i).flatMap (dataRow g body s) =
      (stripe g body s).take (i * g.rowLen s) := by
    induction i with
    | zero => simp
    | succ i ih =>
      rw [Nat.succ_mul, List.take_add, List.range_succ, List.flatMap_append, ih]
      simp [dataRow, dataRowOffset]
  rw [dataPrefix, ← stripe_length, List.take_length]

/-- The last stripe starts within the body, and its exact compact systematic
capacity suffices for the suffix. These bounds suffice for the native copy. -/
structure Fits (g : Shape) (n : Nat) : Prop where
  positive : 0 < g.stripes
  prefixFits : offset (g.stripes-1) g.k g.maximumRow ≤ n
  suffixFits : n ≤ offset (g.stripes-1) g.k g.maximumRow + g.k * g.terminalRow

private theorem ceil_bounds {n d : Nat} (hn : 0 < n) (hd : 0 < d) :
    let q := (n+d-1)/d
    0 < q ∧ (q-1)*d < n ∧ n ≤ q*d := by
  dsimp only
  let q := (n+d-1)/d
  have pos : 1 ≤ q := (Nat.le_div_iff_mul_le hd).mpr (by simp; omega)
  have prev := (Nat.lt_div_iff_mul_lt hd).mp (show q-1 < (n+d-1)/d by change q-1 < q; omega)
  have next := (Nat.div_lt_iff_lt_mul hd).mp (show (n+d-1)/d < q+1 from Nat.lt_succ_self _)
  rw [Nat.succ_mul] at next
  change 0 < q ∧ (q-1)*d < n ∧ n ≤ q*d
  omega

/-- A positive payload and native ceiling divisions supply exactly the bounds
needed for the full-stripe copies and terminal zero fill. -/
theorem fits_shape {g : Shape} {n : Nat} (payload : 0 < n) (data : 0 < g.k) (row : 0 < g.maximumRow)
    (stripes : g.stripes = EncoderRules.stripeCount n g.k g.maximumRow)
    (terminal : g.terminalRow = EncoderRules.terminalSize
      (n - offset (g.stripes-1) g.k g.maximumRow) g.k) : Fits g n := by
  obtain ⟨pos, lower, _⟩ := ceil_bounds payload (Nat.mul_pos data row)
  change 0 < EncoderRules.stripeCount n g.k g.maximumRow at pos
  change (EncoderRules.stripeCount n g.k g.maximumRow-1)*(g.k*g.maximumRow) < n at lower
  rw [← stripes] at pos lower
  have prior : offset (g.stripes-1) g.k g.maximumRow < n := by simpa [offset, Nat.mul_assoc] using lower
  refine ⟨pos, Nat.le_of_lt prior, ?_⟩
  let suffix := n-offset (g.stripes-1) g.k g.maximumRow
  have ns : 0 < suffix := by dsimp [suffix]; omega
  have endAt := (ceil_bounds ns (d := 2*g.k) (by omega)).2.2
  have order (q : Nat) : g.k * (q * 2) = q * (2*g.k) := by ac_rfl
  rw [terminal]
  change n ≤ offset (g.stripes-1) g.k g.maximumRow + g.k * (((suffix + 2*g.k - 1)/(2*g.k))*2)
  rw [order]
  dsimp [suffix] at *
  omega

private theorem next_offset (s k m : Nat) : offset (s+1) k m = offset s k m + k*m := by
  simp [offset, Nat.succ_mul, Nat.add_mul]

theorem packed {g : Shape} {body : Bytes} (fits : Fits g body.length) :
    (List.range g.stripes).flatMap (stripe g body) =
      body ++ List.replicate (offset (g.stripes-1) g.k g.maximumRow + g.k*g.terminalRow - body.length) 0 := by
  have dataPrefix (s) (inside : s ≤ g.stripes-1) :
      (List.range s).flatMap (stripe g body) = body.take (offset s g.k g.maximumRow) := by
    induction s with
    | zero => simp [offset]
    | succ s ih =>
      have bound := Nat.le_trans (Nat.mul_le_mul_right g.maximumRow (Nat.mul_le_mul_right g.k inside))
        fits.prefixFits
      change offset (s+1) g.k g.maximumRow ≤ body.length at bound
      rw [next_offset] at bound
      have full : g.rowLen s = g.maximumRow := if_neg (by omega)
      rw [List.range_succ, List.flatMap_append, ih (by omega), next_offset, List.take_add]
      simp [stripe, stripeData, remaining, dataSize, full, Nat.min_eq_right (by omega :
        g.k * g.maximumRow ≤ body.length - offset s g.k g.maximumRow)]
  let last := g.stripes-1
  have endAt : last+1 = g.stripes := by have := fits.positive; dsimp [last]; omega
  have len : g.rowLen last = g.terminalRow := if_pos endAt
  have enough : body.length - offset last g.k g.maximumRow ≤ g.k*g.terminalRow := by
    have := fits.suffixFits; dsimp [last]; omega
  have rem : (body.drop (offset last g.k g.maximumRow)).take
      (body.length-offset last g.k g.maximumRow) = body.drop (offset last g.k g.maximumRow) := by
    rw [← List.length_drop, List.take_length]
  rw [← endAt, List.range_succ, List.flatMap_append, dataPrefix last (Nat.le_refl _)]
  simp only [List.flatMap_cons, List.flatMap_nil, List.append_nil, stripe, stripeData, dataSize,
    remaining, len, Nat.min_eq_left enough, rem, ← List.append_assoc, List.take_append_drop, endAt]
  have prior := fits.prefixFits
  congr 2
  dsimp [last]
  omega

/-- The ordinal of the parity destination selects the corresponding row of
the prepared systematic coefficient matrix. The kernel reads exactly k rows. -/
noncomputable def rows (kind : Backend.Kind) (g : Shape) (body : Bytes) (s i : Nat) : Bytes :=
  if i < g.k then dataRow g body s i
  else ScalarDecoder.interpolateWith (Backend.kernel kind) g.k FieldWeights.systematic (List.range g.k)
    (dataRow g body s) (WorkRules.target g.k (i-g.k)) (g.rowLen s)

/-- Runtime backend selection preserves every systematic and parity byte. -/
theorem rows_eq (a b : Backend.Kind) (g : Shape) (body : Bytes) :
    rows a g body = rows b g body := by
  funext s i
  simp only [rows, Backend.kernel_eq]

private def systematicSlots (g : Shape) (body : Bytes) (s i : Nat) : Option Bytes :=
  if i < g.k then some (dataRow g body s i) else none

private theorem filter_systematic (k n : Nat) (hk : k ≤ n) :
    ((List.range n).filter fun i => decide (i < k)) = List.range k := by
  obtain ⟨d, rfl⟩ := Nat.exists_eq_add_of_le hk
  induction d with
  | zero =>
    rw [Nat.add_zero]
    exact List.filter_eq_self.mpr (fun i hi => by simpa using List.mem_range.mp hi)
  | succ d ih =>
    rw [Nat.add_succ, List.range_succ, List.filter_append, ih (Nat.le_add_right _ _)]
    simp

private theorem selected_systematic {g : Shape} (hk : g.k ≤ g.width) (body : Bytes) (s : Nat) :
    Codec.selected g (systematicSlots g body) s = List.range g.k := by
  have held (i : Nat) : ((systematicSlots g body s i).isSome) = decide (i < g.k) := by
    by_cases hi : i < g.k <;> simp [systematicSlots, hi]
  simp only [Codec.selected, held, filter_systematic _ _ hk]
  simp

/-- The k copied systematic samples and computed parity samples lie on one
degree-below-k polynomial per symbol column, for arbitrary input bytes. -/
theorem codeword (kind : Backend.Kind) {g : Shape} (layout : ScalarDecoder.Layout g) (body : Bytes) :
    Codec.Encoded (FieldDecoder.representation layout.cap) (rows kind g body) := by
  let slots := systematicSlots g body
  have selected := selected_systematic layout.dataBound body
  have ready : Ready g.stripes g.width g.k slots := by
    intro s _
    exact ⟨List.range g.k, List.nodup_range, by simp, fun i hi =>
      ⟨Nat.lt_of_lt_of_le (List.mem_range.mp hi) layout.dataBound,
        by simp [slots, systematicSlots, List.mem_range.mp hi]⟩⟩
  have computed (s) (hs : s < g.stripes) (i) (hi : i < g.width) (later : g.k ≤ i) :
      (rows kind g body s i).length = g.rowLen s ∧
      FieldDecoder.RowWrites g.k FieldWeights.systematic (List.range g.k) (dataRow g body s)
        i (rows kind g body s i) := by
    rw [rows, if_neg (Nat.not_lt.mpr later), Backend.kernel_eq,
      show WorkRules.target g.k (i-g.k) = i by simp [WorkRules.target]; omega]
    apply ScalarDecoder.interpolate_ok
    · obtain ⟨w, ran, _⟩ := FieldWeights.compute_parity FieldDecoder.tables_correct g.k i layout.positive
        later (by have := layout.cap; omega) _ _ List.length_replicate List.length_replicate
      exact ⟨w, ran⟩
    · simpa using layout.dataCap
    · exact layout.even s hs
    · exact fun j hj => row_length body s (List.mem_range.mp hj)
  have producer : FieldDecoder.Reconstruction g slots (rows kind g body) := by
    refine ⟨?_, ?_, ?_, ?_⟩
    · intro s hs i hi
      by_cases data : i < g.k
      · simpa [rows, data] using row_length body s data
      · exact (computed s hs i hi (Nat.le_of_not_lt data)).1
    · intro s hs i member
      rw [selected s] at member
      simp [slots, systematicSlots, rows, List.mem_range.mp member]
    · intro s hs i hi absent
      exact False.elim (absent (selected s ▸ List.mem_range.mpr hi))
    · intro s hs i hi later _
      obtain ⟨table, w, d, ws, ds, writes⟩ := (computed s hs i hi later).2
      refine ⟨table, w, d, ws, ds, ?_⟩
      intro words ran col hc
      rw [← writes words ran col hc]
      exact ScalarDecoder.agree_samples _ _ _ _ (fun j hj => by simp [rows, List.mem_range.mp hj]) table col 0
  exact Codec.decodedCodeword layout.dataBound layout.even ready
    (KernelDecoder.candidate (producer.toKernel layout.cap layout.dataBound layout.positive ready)
      layout.dataBound (fun _ _ => rfl))

private theorem packed_rows (kind : Backend.Kind) {g : Shape} {body : Bytes} (fits : Fits g body.length) :
    dataBytes g (rows kind g body) =
      body ++ List.replicate (offset (g.stripes-1) g.k g.maximumRow + g.k*g.terminalRow - body.length) 0 := by
  rw [← packed fits]
  unfold dataBytes
  simp only [List.flatMap_def]
  apply congrArg List.flatten
  apply List.map_congr_left
  intro s _
  rw [← concat_data g body s]
  simp only [List.flatMap_def]
  apply congrArg List.flatten
  apply List.map_congr_left
  intro i hi
  simp [rows, List.mem_range.mp hi]

/-- Successful CompactShape construction for this payload on a protocol layout.
The outer caller has supplied the exact output length and sufficient scratch. -/
structure ValidInput (g : Shape) (n : Nat) : Prop where
  layout : ScalarDecoder.Layout g
  payload : 0 < n
  parity : g.k < g.width
  maximum : 2 ≤ g.maximumRow
  evenMaximum : g.maximumRow % 2 = 0
  stripes : g.stripes = EncoderRules.stripeCount n g.k g.maximumRow
  terminal : g.terminalRow = EncoderRules.terminalSize
    (n - offset (g.stripes-1) g.k g.maximumRow) g.k

noncomputable def encode (kind : Backend.Kind) (g : Shape) (body : Bytes) : Option WordRows := by
  classical
  exact if ValidInput g body.length then some (rows kind g body) else none

theorem encode_succeeds (kind : Backend.Kind) {g : Shape} {body : Bytes}
    (valid : ValidInput g body.length) :
    encode kind g body = some (rows kind g body) := by simp [encode, valid]

private theorem returned {kind g body out} (ok : encode kind g body = some out) :
    ScalarDecoder.Layout g ∧ Fits g body.length ∧ rows kind g body = out := by
  classical
  unfold encode at ok
  split at ok
  · rename_i valid
    exact ⟨valid.layout, fits_shape valid.payload valid.layout.positive
      (Nat.lt_of_lt_of_le (by decide) valid.maximum) valid.stripes valid.terminal, Option.some.inj ok⟩
  · contradiction

noncomputable def encoder (kind : Backend.Kind) : Custody.Encoder where
  encode := encode kind
  systematic := by
    intro g body out ok
    obtain ⟨_, fits, rfl⟩ := returned ok
    simp [packed_rows kind fits]
  padding := by
    intro g body out ok byte mem
    obtain ⟨_, fits, rfl⟩ := returned ok
    rw [packed_rows kind fits, List.drop_append_length] at mem
    exact List.eq_of_mem_replicate mem
  lengths := by
    intro g body out ok
    obtain ⟨layout, _, rfl⟩ := returned ok
    exact (codeword kind layout body).lengthEq

theorem encoded {kind g body out} (ok : (encoder kind).encode g body = some out) :
    ∀ layout : ScalarDecoder.Layout g, Codec.Encoded (FieldDecoder.representation layout.cap) out := by
  obtain ⟨_, _, rfl⟩ := returned ok
  exact fun layout => codeword kind layout body

end Sumeragi.Availability.Encoder

namespace Sumeragi.Availability.Backend

/-- From a CommitQC, select a historical honest holder in the live quorum. If
such holders can reopen their stored artifacts and serve the signed codeword
with at most the parity count lost per stripe, all requesters eventually
deliver the retained bytes. The producer and receivers may use different native backends. -/
theorem certifiedRepair {c : Committee} {hist : History c} {log : Broadcast.Persistence}
    (rules : HonestRules hist) (gate : Broadcast.PrepareGate hist log) {v x}
    (qc : CommitQC hist v x) (live : Quorum c)
    {p : Primitives} {src : Source} {g : Shape} (target : src.blockHash = x.blockHash)
    (layout : ScalarDecoder.Layout g) (parity : g.k < g.width)
    (producer : Nat → Kind) (artifact : Nat → Custody.Artifact)
    (requesters : List Nat) (backend : Nat → Kind) (schedules : Nat → Nat → Nat → Progress.Turn)
    (retained : ∀ holder ∈ live, c.Honest holder → Broadcast.HadCustody log holder src.blockHash →
      ∃ pool, Custody.restore (Encoder.encoder (producer holder)) (ScalarDecoder.primitives p) src pool (artifact holder) g =
        some (artifact holder))
    (binding : ∀ holder ∈ live, ∀ s < g.stripes, ∀ i < g.width, ∀ row,
      RowMatches p (artifact holder).frame.value g s i row →
      ∀ bytes, p.rowHash bytes = p.rowHash row → bytes = row)
    (network : ∀ holder ∈ live, c.Honest holder → Broadcast.HadCustody log holder src.blockHash →
      ∀ rows, Encoder.encode (producer holder) g (artifact holder).payload.value = some rows → ∀ peer ∈ requesters,
        Broadcast.BoundedRowLoss src g rows (schedules holder peer))
    (workers : ∀ holder ∈ live, ∀ peer ∈ requesters,
      NativeBroadcast.WorkerService (primitives (backend peer) p) src (artifact holder).frame.value
        (artifact holder).header g (g.width-g.k) (schedules holder peer)) :
    ∃ holder, holder ∈ live ∧ c.Honest holder ∧ Broadcast.HadCustody log holder src.blockHash ∧
      ∃ cut, ∀ peer ∈ requesters,
        (∃ t < cut, Progress.Issued (primitives (backend peer) p) src (artifact holder).frame.value
          (artifact holder).header g (schedules holder peer) t (artifact holder).payload.value) ∧
        ∀ u, cut ≤ u →
        (Progress.run (primitives (backend peer) p) src (artifact holder).frame.value
          (artifact holder).header g (schedules holder peer) u).phase = .delivered (artifact holder).payload.value := by
  obtain ⟨holder, member, honest, stored⟩ := Broadcast.liveHolder rules gate qc live
  rw [← target] at stored
  obtain ⟨_, restored⟩ := retained holder member honest stored
  obtain ⟨prepared, rows, code, original⟩ := Custody.restoredEncoding restored
  refine ⟨holder, member, honest, stored, ?_⟩
  simp only [primitives_eq] at workers ⊢
  obtain ⟨cut, complete⟩ := Progress.allEventuallyDeliveredWhileRunnable requesters _ prepared original
    (fun s hs i hi => binding holder member s hs i hi _ (original.matchesRow s hs i hi))
    (FieldDecoder.recovers (ScalarDecoder.driver p layout) layout.cap (Encoder.encoded code layout))
    (fun peer requested => Broadcast.boundedLossRowService ⟨layout.positive, parity⟩ original
      (network holder member honest stored rows code peer requested))
    (fun peer requested => (NativeBroadcast.worker_iff_runnable prepared (g.width-g.k) (by omega) _).mp
      (workers holder member peer requested))
  exact ⟨cut, fun peer requested => ⟨Progress.issuedBefore (complete peer requested cut (Nat.le_refl _)),
    complete peer requested⟩⟩

end Sumeragi.Availability.Backend
