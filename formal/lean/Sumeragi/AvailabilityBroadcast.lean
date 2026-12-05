import Sumeragi.Safety
import Sumeragi.AvailabilityCodec

/-! Payload custody at the consensus boundary (§§4.3, 6.5, 7.4, 12.8).
A published Prepare requires source-checked execution and an ordered body write.
Commit voters may learn a PrepareQC before acquiring the body themselves. -/

namespace Sumeragi.Availability.Broadcast

/-- Per-key logical history of body writes, Prepare reservations and the persistence
watermark covering each externally exposed signature. Indices refer to the original
write/signature across a restart or retransmission. -/
structure Persistence where
  bodyAt : Nat → Nat → Option Nat   -- key, write index → verified body block hash
  fence : Nat → Nat → Nat           -- key, signing slot → covering record index
  watermark : Nat → Nat → Nat       -- key, signing slot → highest durable write at exposure

/-- Interfaces of Core's execute-before-Prepare check and the driver's FIFO O2
barrier. An already-restored body refers back to its original durable write. -/
structure PrepareGate {c : Committee} (h : History c) (log : Persistence) : Prop where
  storeBeforeRecord : ∀ {p t v x}, c.Honest p → h.events p t = .prepare v x →
    ∃ i, log.bodyAt p i = some x.blockHash ∧ i ≤ log.fence p t
  releaseAfterRecord : ∀ {p t v x}, c.Honest p → h.events p t = .prepare v x →
    log.fence p t ≤ log.watermark p t

/-- The body was written by the time an original signature became externally
visible. This historical predicate survives subsequent pruning or media loss. -/
def HadCustody (log : Persistence) (p bh : Nat) : Prop :=
  ∃ t i, log.bodyAt p i = some bh ∧ i ≤ log.watermark p t

private theorem signerHadCustody {c : Committee} {h : History c} {log : Persistence}
    (gate : PrepareGate h log) {p t v x} (honest : c.Honest p)
    (vote : h.events p t = .prepare v x) : HadCustody log p x.blockHash := by
  obtain ⟨i, stored, prior⟩ := gate.storeBeforeRecord honest vote
  exact ⟨t, i, stored, Nat.le_trans prior (gate.releaseAfterRecord honest vote)⟩

private theorem honestCount (members : List Nat) (signer faulty : Nat → Bool) :
    members.countP signer ≤
      (members.filter (fun p => signer p && !faulty p)).length + members.countP faulty := by
  induction members with
  | nil => simp
  | cons p ps ih =>
    cases a : signer p <;> cases b : faulty p <;>
      simp [a, b] at * <;> omega

/-- At least n−2f distinct honest keys had stored the exact certified block by
their Prepare exposures. For a 3f+1 committee this is f+1. -/
theorem prepareHolders {c : Committee} {h : History c} {log : Persistence}
    (gate : PrepareGate h log) {v x} (qc : PrepareQC h v x) :
    ∃ peers : List Nat, peers.Nodup ∧ c.q - c.f ≤ peers.length ∧
      ∀ p ∈ peers, p ∈ c.members ∧ c.Honest p ∧ HadCustody log p x.blockHash := by
  obtain ⟨q, signed⟩ := qc
  let peers := c.members.filter (fun p => q.bitmap p && !c.faulty p)
  refine ⟨peers, c.unique.filter _, ?_, ?_⟩
  · have count := honestCount c.members q.bitmap c.faulty
    rw [q.exactSize] at count
    have bound : c.members.countP c.faulty ≤ c.f := c.faultBound
    dsimp [peers]
    omega
  · intro p hp
    obtain ⟨member, inFilter⟩ := List.mem_filter.mp hp
    obtain ⟨signer, notFaulty⟩ := Bool.and_eq_true_iff.mp inFilter
    have honest : c.Honest p := by simpa [Committee.Honest] using notFaulty
    obtain ⟨t, vote⟩ := signed p ⟨member, signer⟩
    exact ⟨member, honest, signerHadCustody gate honest vote⟩

/-- A CommitQC entails the same holder lower bound through its genuine PrepareQC.
The holder list can differ from the CommitQC bitmap. -/
theorem commitHolders {c : Committee} {h : History c} {log : Persistence}
    (rules : HonestRules h) (gate : PrepareGate h log) {v x} (qc : CommitQC h v x) :
    ∃ peers : List Nat, peers.Nodup ∧ c.q - c.f ≤ peers.length ∧
      ∀ p ∈ peers, p ∈ c.members ∧ c.Honest p ∧ HadCustody log p x.blockHash :=
  prepareHolders gate (qc.honestPrepare rules)

/-- Any live quorum intersects the prepared signers in an honest historical
holder. Serving this requester additionally requires retention and fair service. -/
theorem liveHolder {c : Committee} {h : History c} {log : Persistence}
    (rules : HonestRules h) (gate : PrepareGate h log) {v x} (qc : CommitQC h v x)
    (live : Quorum c) : ∃ p, p ∈ live ∧ c.Honest p ∧ HadCustody log p x.blockHash := by
  obtain ⟨q, signed⟩ := qc.honestPrepare rules
  obtain ⟨p, inPrepare, inLive, honest⟩ := q.honestIntersection live
  obtain ⟨t, vote⟩ := signed p inPrepare
  exact ⟨p, inLive, honest, signerHadCustody gate honest vote⟩

/-- Honest recipients can finish reconstruction in different views, using different
row sets and different CommitQCs. A shared consensus context still gives byte-for-byte
agreement on the certified block, including after a selective broadcast. -/
theorem certifiedPayloadAgreement {c : Committee} {hist : History c} (rules : HonestRules hist)
    {v w x y} (first : CommitQC hist v x) (second : CommitQC hist w y)
    {p : Primitives} {sx fx hx gx slotsx a sy fy hy gy slotsy b}
    (bindHeader : p.headerHash hx = p.headerHash hy → hx = hy)
    (bindPayload : p.payloadHash a = p.payloadHash b → a = b)
    (left : Delivered p sx fx hx gx slotsx a) (right : Delivered p sy fy hy gy slotsy b)
    (leftTarget : sx.blockHash = x.blockHash) (rightTarget : sy.blockHash = y.blockHash) : a = b :=
  payloadAgreement bindHeader bindPayload left right
    (leftTarget.trans ((congrArg Value.blockHash (agreement rules first second)).trans rightTarget.symm))

/-- The Rust dissemination cursor after the manifest, in stripe-major signed
indices. The sentinel is the total row count. -/
def nextRow (data parity stripes i : Nat) : Nat :=
  let width := data + parity
  let count := stripes * width
  let last := i % width + 1
  if last = data then
    if i + 1 + parity = count then data else i + 1 + parity
  else if last = width then min (i + 1 + data) count else i + 1

/-- Count only completed per-peer row sends. A refused ticket retains its index. -/
def cursor (data parity stripes : Nat) : Nat → Nat
  | 0 => 0
  | k+1 => nextRow data parity stripes (cursor data parity stripes k)

private theorem column (stripe width j : Nat) (hj : j < width) :
    (stripe * width + j) % width = j := by
  simp [Nat.add_mod, Nat.mod_eq_of_lt hj]

private theorem contiguous {data parity stripes base start len : Nat}
    (head : cursor data parity stripes start = base)
    (step : ∀ j, j+1 < len → nextRow data parity stripes (base+j) = base+j+1)
    {j : Nat} (hj : j < len) : cursor data parity stripes (start+j) = base+j := by
  induction j with
  | zero => simpa using head
  | succ j ih =>
    rw [show start + (j+1) = (start+j)+1 by omega, cursor, ih (by omega), step j hj]
    omega

private theorem dataRun {d p s i start : Nat} (hp : 0 < p)
    (head : cursor d p s start = i*(d+p)) {j : Nat} (hj : j < d) :
    cursor d p s (start+j) = i*(d+p)+j := by
  apply contiguous head (len := d) _ hj
  intro col inside
  simp [nextRow, column i (d+p) col (by omega), show col+1 ≠ d by omega,
    show col+1 ≠ d+p by omega]

private theorem afterData {d p s i : Nat} (hd : 0 < d) (hp : 0 < p) :
    nextRow d p s (i*(d+p)+(d-1)) =
      (if (i+1)*(d+p) = s*(d+p) then d else (i+1)*(d+p)) := by
  have last : d-1+1 = d := by omega
  simp only [nextRow, column i (d+p) (d-1) (by omega), last, if_true, Nat.add_mul,
    Nat.one_mul]
  rw [show i*(d+p)+(d-1)+1+p = i*(d+p)+(d+p) by omega]

/-- For every stripe, the first stripes × data completed sends include each of
its systematic rows at the stated ordinal. -/
theorem systematicRow {d p s : Nat} (hd : 0 < d) (hp : 0 < p) {i j : Nat}
    (hi : i < s) (hj : j < d) : cursor d p s (i*d+j) = i*(d+p)+j := by
  suffices head : ∀ i < s, cursor d p s (i*d) = i*(d+p) from dataRun hp (head i hi) hj
  intro i less
  induction i with
  | zero => simp [cursor]
  | succ i ih =>
    have last := dataRun hp (ih (by omega)) (j := d-1) (by omega)
    rw [show (i+1)*d = (i*d+(d-1))+1 by rw [Nat.add_mul]; simp; omega, cursor, last,
      afterData hd hp, if_neg]
    exact Nat.ne_of_lt (Nat.mul_lt_mul_of_pos_right less (by omega))

private theorem parityRun {d p s i start : Nat}
    (head : cursor d p s start = i*(d+p)+d) {j : Nat} (hj : j < p) :
    cursor d p s (start+j) = i*(d+p)+d+j := by
  apply contiguous head (len := p) _ hj
  intro col inside
  rw [Nat.add_assoc, nextRow, column i (d+p) (d+col) (by omega)]
  rw [if_neg (show d+col+1 ≠ d by omega), if_neg (show d+col+1 ≠ d+p by omega)]

private theorem afterParity {d p s i : Nat} (hp : 0 < p) :
    nextRow d p s (i*(d+p)+d+(p-1)) = min ((i+1)*(d+p)+d) (s*(d+p)) := by
  rw [Nat.add_assoc, nextRow, column i (d+p) (d+(p-1)) (by omega)]
  have last : d+(p-1)+1 = d+p := by omega
  rw [last, if_neg (show d+p ≠ d by omega), if_pos rfl, Nat.add_mul, Nat.one_mul]
  congr 1
  omega

/-- Every repair row follows the entire systematic pass, once at its canonical
signed index. In particular parity for stripe zero cannot delay data for later stripes. -/
theorem parityRow {d p s : Nat} (hd : 0 < d) (hp : 0 < p) {i j : Nat}
    (hi : i < s) (hj : j < p) : cursor d p s (s*d+i*p+j) = i*(d+p)+d+j := by
  suffices head : ∀ i < s, cursor d p s (s*d+i*p) = i*(d+p)+d from parityRun (head i hi) hj
  intro i less
  induction i with
  | zero =>
    have prior : s-1 < s := by omega
    have last := systematicRow hd hp prior (j := d-1) (by omega)
    have succ : s-1+1 = s := by omega
    have ordinal : s*d = ((s-1)*d+(d-1))+1 := by
      conv => lhs; rw [← succ, Nat.add_mul, Nat.one_mul]
      omega
    simp only [Nat.zero_mul, Nat.add_zero, Nat.zero_add]
    rw [ordinal, cursor, last, afterData hd hp, succ, if_pos rfl]
  | succ i ih =>
    have last := parityRun (ih (by omega)) (j := p-1) (by omega)
    have ordinal : s*d+(i+1)*p = (s*d+i*p+(p-1))+1 := by
      rw [Nat.add_mul, Nat.one_mul]; omega
    rw [ordinal, cursor, last, afterParity hp, Nat.min_eq_left]
    have bound := Nat.mul_le_mul_right (d+p) (show i+1+1 ≤ s by omega)
    rw [Nat.add_mul (i+1) 1, Nat.one_mul] at bound
    omega

/-- The next index after the last parity row is the one-past-end sentinel. -/
theorem streamEnds {d p s : Nat} (hd : 0 < d) (hp : 0 < p) (hs : 0 < s) :
    cursor d p s (s*(d+p)) = s*(d+p) := by
  have last := parityRow (s := s) hd hp (i := s-1) (j := p-1) (by omega) (by omega)
  have succ : s-1+1 = s := by omega
  have ordinal : s*(d+p) = (s*d+(s-1)*p+(p-1))+1 := by
    rw [Nat.mul_add]
    conv => lhs; arg 2; rw [← succ, Nat.add_mul, Nat.one_mul]
    omega
  conv => lhs; arg 4; rw [ordinal]
  rw [cursor, last, afterParity hp, succ, Nat.min_eq_right (by omega)]

/-- A repairer forwards a row of its original codeword with the original signed
flat index. Shape arithmetic translates that index to the receiver's coordinates. -/
def chunkAt (src : Source) (g : Shape) (rows : WordRows) (index : Nat) : Chunk :=
  let stripe := index / g.width
  let col := index % g.width
  ⟨src.instanceId, src.height, src.blockHash, stripe, col, rows stripe col⟩

/-- Lossless service of the systematic pass of one original holder to one requester.
A completed native send must actually reach the receiver and get a funded admission
turn. Arrival times can be unrelated to send ordinals. -/
def LosslessPrefix (src : Source) (g : Shape) (rows : WordRows)
    (schedule : Nat → Progress.Turn) : Prop :=
  ∀ k < g.stripes*g.k, ∃ t, schedule t = .row
    (chunkAt src g rows (cursor g.k (g.width-g.k) g.stripes k)) true

/-- A holder that serves the first stripes × data rows losslessly supplies the
threshold in every stripe, even if every parity row is lost. -/
theorem losslessRowService {p src f h g rows body schedule}
    (layout : 0 < g.k ∧ g.k < g.width)
    (original : Progress.Original p f h g rows body)
    (sent : LosslessPrefix src g rows schedule) : Progress.RowService p src f g schedule := by
  intro s hs
  refine ⟨List.range g.k, List.nodup_range, by simp, ?_⟩
  intro i inRange
  have inside := List.mem_range.mp inRange
  have colBound : i < g.width := Nat.lt_trans inside layout.2
  have endStripe := Nat.mul_le_mul_right g.k (show s+1 ≤ g.stripes by omega)
  rw [Nat.add_mul, Nat.one_mul] at endStripe
  obtain ⟨t, arrived⟩ := sent (s*g.k+i) (by omega)
  have emitted := systematicRow (s := g.stripes) layout.1 (p := g.width-g.k) (by omega) hs inside
  rw [show g.k+(g.width-g.k) = g.width by omega] at emitted
  rw [emitted] at arrived
  have stripeEq : (s*g.width+i) / g.width = s := by
    rw [Nat.mul_comm s g.width, Nat.mul_add_div (by omega), Nat.div_eq_of_lt colBound, Nat.add_zero]
  have colEq := column s g.width i colBound
  simp only [chunkAt, stripeEq, colEq] at arrived
  exact ⟨colBound, t, _, arrived,
    ⟨rfl, rfl, rfl, hs, colBound, original.matchesRow s hs i colBound⟩, rfl, rfl⟩

/-- Ordinal at which a retained source sends this coordinate. All systematic
rows of every stripe precede the first parity row. -/
def sendOrdinal (g : Shape) (s i : Nat) : Nat :=
  if i < g.k then s*g.k+i
  else g.stripes*g.k + s*(g.width-g.k) + (i-g.k)

/-- Both cases are real sends before the one-past-end sentinel. -/
theorem sendOrdinal_lt {g : Shape} (hk : g.k ≤ g.width) {s i}
    (hs : s < g.stripes) (hi : i < g.width) : sendOrdinal g s i < g.stripes*g.width := by
  by_cases data : i < g.k
  · rw [sendOrdinal, if_pos data]
    have endStripe := Nat.mul_le_mul_right g.k (show s+1 ≤ g.stripes from hs)
    have endData := Nat.mul_le_mul_left g.stripes hk
    rw [Nat.add_mul, Nat.one_mul] at endStripe
    omega
  · rw [sendOrdinal, if_neg data]
    have endStripe := Nat.mul_le_mul_right (g.width-g.k) (show s+1 ≤ g.stripes from hs)
    rw [Nat.add_mul, Nat.one_mul] at endStripe
    have endStream := Nat.mul_add g.stripes g.k (g.width-g.k)
    rw [show g.k + (g.width-g.k) = g.width by omega] at endStream
    omega

theorem cursor_at_sendOrdinal {g : Shape} (hk : 0 < g.k) (hp : g.k < g.width)
    {s i} (hs : s < g.stripes) (hi : i < g.width) :
    cursor g.k (g.width-g.k) g.stripes (sendOrdinal g s i) = s*g.width+i := by
  have width : g.k+(g.width-g.k) = g.width := by omega
  by_cases data : i < g.k
  · simpa only [sendOrdinal, if_pos data, width] using
      (systematicRow (p := g.width-g.k) hk (by omega) hs data)
  · have row := parityRow (d := g.k) (p := g.width-g.k) hk (by omega) hs
      (j := i-g.k) (by omega)
    simp only [sendOrdinal, if_neg data, row, width]
    omega

/-- Each requester can lose different send ordinals. In each stripe at most
its parity count may be lost. The remaining sends reach a funded receiver
turn carrying the source's actual row. Delay, duplication and order are free. -/
def BoundedRowLoss (src : Source) (g : Shape) (rows : WordRows)
    (schedule : Nat → Progress.Turn) : Prop :=
  ∃ lost : Nat → Bool, ∀ s < g.stripes,
    (List.range g.width).countP (fun i => lost (sendOrdinal g s i)) ≤ g.width-g.k ∧
    ∀ i < g.width, lost (sendOrdinal g s i) = false → ∃ t, schedule t = .row
      (chunkAt src g rows (cursor g.k (g.width-g.k) g.stripes (sendOrdinal g s i))) true

/-- Counting loss over the native sender's two passes supplies the receiver's
distinct, authenticated row threshold even when systematic rows are lost. -/
theorem boundedLossRowService {p src f h g rows body schedule}
    (layout : 0 < g.k ∧ g.k < g.width) (original : Progress.Original p f h g rows body)
    (service : BoundedRowLoss src g rows schedule) : Progress.RowService p src f g schedule := by
  obtain ⟨lost, service⟩ := service
  intro s hs
  obtain ⟨budget, arrived⟩ := service s hs
  let omitted := fun i => lost (sendOrdinal g s i)
  let indices := (List.range g.width).filter fun i => !omitted i
  have count := List.length_eq_countP_add_countP omitted (l := List.range g.width)
  change (List.range g.width).countP omitted ≤ g.width-g.k at budget
  have enough : g.k ≤ indices.length := by
    dsimp only [indices]
    rw [← List.countP_eq_length_filter]
    simp only [List.length_range, Bool.not_eq_true, Bool.decide_eq_false] at count
    have hk := layout.2
    omega
  refine ⟨indices, List.nodup_range.filter _, enough, ?_⟩
  intro i member
  obtain ⟨inRange, delivered⟩ := List.mem_filter.mp member
  have hi := List.mem_range.mp inRange
  obtain ⟨t, row⟩ := arrived i hi (by simpa [omitted] using delivered)
  rw [cursor_at_sendOrdinal layout.1 layout.2 hs hi] at row
  have stripe : (s*g.width+i) / g.width = s := by
    rw [Nat.mul_comm s g.width, Nat.mul_add_div (by omega), Nat.div_eq_of_lt hi, Nat.add_zero]
  simp only [chunkAt, stripe, column s g.width i hi] at row
  exact ⟨hi, t, _, row, ⟨rfl, rfl, rfl, hs, hi, original.matchesRow s hs i hi⟩, rfl, rfl⟩

/-- After a non-genesis CommitQC, a live quorum contains a correct historical
holder. If its original codeword remains available for lossless systematic repair
to the requesting peers, all of them acquire exactly that payload by a common cut.
The O2 receipt alone gives no retention guarantee after loss or pruning. -/
theorem certifiedRepair {c : Committee} {hist : History c} {log : Persistence}
    (rules : HonestRules hist) (gate : PrepareGate hist log) {v x} (qc : CommitQC hist v x)
    (live : Quorum c) (requesters : List Nat)
    {p src f h g rows body} (prepared : Verified p src f h g) (target : src.blockHash = x.blockHash)
    (parity : g.k < g.width) (original : Progress.Original p f h g rows body)
    (binding : Progress.RowBinding p g rows) (mds : Progress.Recovers p g rows)
    (schedules : Nat → Nat → Nat → Progress.Turn)
    (repair : ∀ holder ∈ live, c.Honest holder → HadCustody log holder src.blockHash →
      ∀ peer ∈ requesters, LosslessPrefix src g rows (schedules holder peer))
    (workers : ∀ holder ∈ live, ∀ peer ∈ requesters,
      Progress.RunnableService p src f h g (schedules holder peer)) :
    ∃ holder, holder ∈ live ∧ c.Honest holder ∧ HadCustody log holder src.blockHash ∧
      ∃ cut, ∀ peer ∈ requesters, ∀ u, cut ≤ u →
        (Progress.run p src f h g (schedules holder peer) u).phase = .delivered body := by
  obtain ⟨holder, member, honest, stored⟩ := liveHolder rules gate qc live
  rw [← target] at stored
  refine ⟨holder, member, honest, stored, ?_⟩
  apply Progress.allEventuallyDeliveredWhileRunnable requesters _ prepared original binding mds _
    (workers holder member)
  intro peer requested
  exact losslessRowService ⟨prepared.nonempty.2.1, parity⟩ original
    (repair holder member honest stored peer requested)

/-- Conditional totality for one signed broadcast, including a faulty origin. The
first successful acquisition establishes the codeword and its payload. Other online
recipients may recover it from different subsets, long after that first delivery. -/
theorem totalityAfterDelivery {F : Type u} [Lean.Grind.Field F] [DecidableEq F]
    {p src f h g held body} {r : Codec.Representation F g}
    (first : Delivered p src f h g held body) (decoder : Codec.Decoder r p)
    (even : ∀ s < g.stripes, g.rowLen s % 2 = 0)
    (binding : ∀ s < g.stripes, ∀ i < g.width, ∀ row, RowMatches p f g s i row →
      ∀ bytes, p.rowHash bytes = p.rowHash row → bytes = row)
    {Peer : Type} (online : List Peer) (schedules : Peer → Nat → Progress.Turn)
    (network : ∀ peer ∈ online, Progress.RowService p src f g (schedules peer))
    (worker : ∀ peer ∈ online, Progress.RunnableService p src f h g (schedules peer)) :
    ∃ cut, ∀ peer ∈ online, ∀ u, cut ≤ u →
      (Progress.run p src f h g (schedules peer) u).phase = .delivered body := by
  obtain ⟨rows, decoded, checks, systematic, padding, len, hash⟩ := first.verified
  have original : Progress.Original p f h g rows body :=
    ⟨fun s hs i hi => (checks s hs i hi).1, systematic, padding, len, hash⟩
  have codeword := Codec.decodedCodeword first.manifest.nonempty.2.2 even first.ready
    (decoder.returned held rows decoded)
  exact Progress.allEventuallyDeliveredWhileRunnable online schedules first.manifest original
    (fun s hs i hi => binding s hs i hi _ (original.matchesRow s hs i hi))
    (Codec.recovers codeword decoder) network worker

end Sumeragi.Availability.Broadcast
