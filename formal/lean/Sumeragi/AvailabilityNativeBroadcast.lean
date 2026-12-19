import Sumeragi.AvailabilityBroadcast
import Sumeragi.AvailabilityNativeFrontier
import Sumeragi.AvailabilityPairLiveness

/-! Same-broadcast delivery with worker fairness stated on the native readiness
guard. The cursor at a given turn is computed from that receiver's collecting
calls in the schedule prefix, including rejected and duplicate offers. -/
namespace Sumeragi.Availability.NativeBroadcast

open NativeFrontier (Offer Collecting)

private noncomputable def record (p : Primitives) (src : Source) (f : Frame) (g : Shape)
    (st : Progress.State) (turn : Progress.Turn) (calls : List Offer) : List Offer := by
  classical
  exact match st.phase, turn with
  | .collecting, .row c funded =>
    if funded = true ∧ Admits p src f g c then .passed c :: calls
    else .refused (c.stripe*g.width + c.index) c.bytes :: calls
  | _, _ => calls

/-- Native row calls up to (and excluding) turn `t`, in newest-first order.
Polling and sharing do not insert rows into a collecting buffer. -/
noncomputable def callsAt (p : Primitives) (src : Source) (f : Frame) (h : Header) (g : Shape)
    (schedule : Nat → Progress.Turn) : Nat → List Offer
  | 0 => []
  | t+1 => record p src f g (Progress.run p src f h g schedule t) (schedule t)
      (callsAt p src f h g schedule t)

private theorem record_step {p src f h g st calls hist}
    (before : Collecting p src f h g calls hist st.slots) (turn : Progress.Turn) :
    ∃ next, Collecting p src f h g (record p src f g st turn calls) next
      (Progress.step p src f h g st turn).slots := by
  classical
  obtain ⟨slots, phase⟩ := st
  cases phase <;> cases turn <;> try exact ⟨_, before⟩
  case collecting.row c funded =>
    cases funded with
    | false =>
      simpa [record, Progress.step] using
        (Exists.intro hist (before.refused (c.stripe*g.width + c.index) c.bytes))
    | true =>
      by_cases valid : Admits p src f g c
      · cases held : slots c.stripe c.index with
        | none => exact ⟨_, by simpa [record, Progress.step, valid, held] using before.fresh valid held⟩
        | some bytes => exact ⟨_, by simpa [record, Progress.step, valid, held] using before.duplicate valid held⟩
      · exact ⟨_, by simpa [record, Progress.step, valid] using
            before.refused (c.stripe*g.width + c.index) c.bytes⟩
  case collecting.reconstruct funded =>
    cases funded with
    | false => exact ⟨_, before⟩
    | true =>
      cases ret : Progress.checkedDecode p f h g slots <;> exact ⟨_, by simpa [Progress.step, record, ret] using before⟩
  case material.share bytes funded =>
    cases funded <;> exact ⟨_, before⟩

/-- Every prefix gives a valid interleaving of native collecting calls. Its
successful rows are exactly the occupied slots of the temporal receiver. -/
theorem callsAt_collecting {p src f h g} (prepared : Verified p src f h g)
    (schedule : Nat → Progress.Turn) (t : Nat) :
    ∃ hist, Collecting p src f h g (callsAt p src f h g schedule t) hist
      (Progress.run p src f h g schedule t).slots := by
  induction t with
  | zero => exact ⟨[], .start prepared⟩
  | succ t ih =>
    obtain ⟨hist, before⟩ := ih
    exact record_step before (schedule t)

/-- The source-extracted reconstruction gate of the receiver at this schedule prefix. -/
noncomputable def enabled (p : Primitives) (src : Source) (f : Frame) (h : Header) (g : Shape)
    (parity : Nat) (schedule : Nat → Progress.Turn) (t : Nat) : Prop :=
  let buffer := NativeFrontier.runCalls g.stripes g.k parity (callsAt p src f h g schedule t)
  NativeRules.incomplete buffer.cursor.stripe g.stripes = false

theorem enabled_iff_ready {p src f h g} (prepared : Verified p src f h g) (parity : Nat)
    (width : g.width = g.k + parity) (schedule : Nat → Progress.Turn) (t : Nat) :
    enabled p src f h g parity schedule t ↔
      Ready g.stripes g.width g.k (Progress.run p src f h g schedule t).slots := by
  obtain ⟨_, before⟩ := callsAt_collecting prepared schedule t
  exact NativeFrontier.calls_guard_iff_ready before parity width

/-- Fair row service eventually enables reconstruction on the exact native call prefix
of every later turn at which the receiver is still collecting. -/
theorem eventuallyEnabled {p src f h g schedule} (prepared : Verified p src f h g)
    (parity : Nat) (width : g.width = g.k + parity) (network : Progress.RowService p src f g schedule) :
    ∃ cut, ∀ t, cut ≤ t → (Progress.run p src f h g schedule t).phase = .collecting →
      enabled p src f h g parity schedule t := by
  obtain ⟨cut, ready⟩ := Progress.cutReady (h := h) network
  exact ⟨cut, fun t later collecting => (enabled_iff_ready prepared parity width schedule t).mpr
    (ready t later collecting)⟩

/-- If one stripe is permanently restricted below its threshold, the native guard
stays closed at every turn, regardless of the rows served on other stripes. -/
theorem withheldGuardClosed {p src f h g schedule s} (prepared : Verified p src f h g)
    (parity : Nat) (width : g.width = g.k + parity)
    (inside : s < g.stripes) (allowed : List Nat) (short : allowed.length < g.k)
    (withheld : ∀ t c, schedule t = .row c true → Admits p src f g c →
      c.stripe = s → c.index ∈ allowed) (t : Nat) :
    ¬ enabled p src f h g parity schedule t :=
  fun guard => Progress.withheldNotReady inside allowed short withheld t
    ((enabled_iff_ready prepared parity width schedule t).mp guard)

/-- An enabled collecting receiver eventually receives a funded reconstruction
turn. A receiver holding material eventually receives a funded sharing turn. -/
structure WorkerService (p : Primitives) (src : Source) (f : Frame) (h : Header) (g : Shape)
    (parity : Nat) (schedule : Nat → Progress.Turn) : Prop where
  reconstruct : ∀ t, (Progress.run p src f h g schedule t).phase = .collecting →
    enabled p src f h g parity schedule t → ∃ u, t ≤ u ∧ schedule u = .reconstruct true
  share : ∀ t b, (Progress.run p src f h g schedule t).phase = .material b →
    ∃ u, t ≤ u ∧ schedule u = .share true

/-- The two worker obligations coincide on each reachable, prepared prefix. -/
theorem worker_iff_runnable {p src f h g} (prepared : Verified p src f h g) (parity : Nat)
    (width : g.width = g.k + parity) (schedule : Nat → Progress.Turn) :
    WorkerService p src f h g parity schedule ↔ Progress.RunnableService p src f h g schedule := by
  constructor
  · intro worker
    exact ⟨fun t collecting ready => worker.reconstruct t collecting
      ((enabled_iff_ready prepared parity width schedule t).mpr ready), worker.share⟩
  · intro worker
    exact ⟨fun t collecting native => worker.reconstruct t collecting
      ((enabled_iff_ready prepared parity width schedule t).mp native), worker.share⟩

/-- Funded reconstruction and sharing on the receiver's own prefix eventually
produce persistent custody of the original body and its delivery evidence. -/
theorem eventuallyDelivered {p src f h g rows body schedule}
    (prepared : Verified p src f h g) (parity : Nat) (width : g.width = g.k + parity)
    (original : Progress.Original p f h g rows body) (binding : Progress.RowBinding p g rows)
    (codec : Progress.Recovers p g rows) (network : Progress.RowService p src f g schedule)
    (worker : WorkerService p src f h g parity schedule) :
    ∃ t, ∀ u, t ≤ u → (Progress.run p src f h g schedule u).phase = .delivered body ∧
      Delivered p src f h g (Progress.run p src f h g schedule u).slots body :=
  Progress.eventuallyDeliveredWhileRunnable prepared original binding codec network
    ((worker_iff_runnable prepared parity width schedule).mp worker)

/-- Once any receiver delivers, all fairly served peers in this finite group
deliver the same bytes. Their native cursors and erasure patterns may differ. -/
theorem totalityAfterDelivery {F : Type u} [Lean.Grind.Field F] [DecidableEq F]
    {p src f h g held body} {r : Codec.Representation F g}
    (first : Delivered p src f h g held body) (decoder : Codec.Decoder r p)
    (even : ∀ s < g.stripes, g.rowLen s % 2 = 0)
    (parity : Nat) (width : g.width = g.k + parity)
    (binding : ∀ s < g.stripes, ∀ i < g.width, ∀ row, RowMatches p f g s i row →
      ∀ bytes, p.rowHash bytes = p.rowHash row → bytes = row)
    {Peer : Type} (online : List Peer) (schedules : Peer → Nat → Progress.Turn)
    (network : ∀ peer ∈ online, Progress.RowService p src f g (schedules peer))
    (worker : ∀ peer ∈ online, WorkerService p src f h g parity (schedules peer)) :
    ∃ cut, ∀ peer ∈ online, ∀ u, cut ≤ u →
      (Progress.run p src f h g (schedules peer) u).phase = .delivered body :=
  Broadcast.totalityAfterDelivery first decoder even binding online schedules network
    (fun peer member => (worker_iff_runnable first.manifest parity width _).mp (worker peer member))

/-- For two data rows and one parity row, the concrete word and byte decoder
discharges the codec premise in the same native-guard totality result. -/
theorem pairTotalityAfterDelivery {p : Primitives} {g : Shape} {src f h held body}
    (width : g.width = 3) (k : g.k = 2)
    (first : Delivered (PairRecovery.withDecoder p) src f h g held body)
    (binding : ∀ s < g.stripes, ∀ i < g.width, ∀ row,
      RowMatches (PairRecovery.withDecoder p) f g s i row →
      ∀ bytes, p.rowHash bytes = p.rowHash row → bytes = row)
    {Peer : Type} (online : List Peer) (schedules : Peer → Nat → Progress.Turn)
    (network : ∀ peer ∈ online, Progress.RowService (PairRecovery.withDecoder p) src f g (schedules peer))
    (worker : ∀ peer ∈ online, WorkerService (PairRecovery.withDecoder p) src f h g 1 (schedules peer)) :
    ∃ cut, ∀ peer ∈ online, ∀ u, cut ≤ u →
      (Progress.run (PairRecovery.withDecoder p) src f h g (schedules peer) u).phase = .delivered body :=
  PairRecovery.totalityAfterDelivery width k first binding online schedules network
    (fun peer member => (worker_iff_runnable first.manifest 1 (by omega) _).mp (worker peer member))

end Sumeragi.Availability.NativeBroadcast
