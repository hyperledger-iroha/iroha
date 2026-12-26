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

/-- A completed send advances to the same column of the next stripe. At the
last stripe it wraps to the next column, or stops at the total row count.
Signed indices keep their stripe-major layout throughout. -/
def nextRow (data parity stripes i : Nat) : Nat :=
  let width := data + parity
  let count := stripes * width
  if i + width < count then i + width
  else if i + 1 < count then i % width + 1 else count

/-- Count only completed per-peer row sends. A refused ticket retains its index. -/
def cursor (data parity stripes : Nat) : Nat → Nat
  | 0 => 0
  | k+1 => nextRow data parity stripes (cursor data parity stripes k)

private theorem column (stripe width j : Nat) (hj : j < width) :
    (stripe * width + j) % width = j := by
  simp [Nat.add_mod, Nat.mod_eq_of_lt hj]

private theorem columnRun {d p s j : Nat} (hj : j < d+p)
    (head : cursor d p s (j*s) = j) {i : Nat} (hi : i < s) :
    cursor d p s (j*s+i) = i*(d+p)+j := by
  induction i with
  | zero => simpa using head
  | succ i ih =>
    have bound := Nat.mul_le_mul_right (d+p) (show i+1+1 ≤ s from hi)
    rw [Nat.succ_mul, Nat.succ_mul] at bound
    rw [← Nat.add_assoc, cursor, ih (by omega), Nat.succ_mul]
    simp only [nextRow, if_pos (show i*(d+p)+j+(d+p) < s*(d+p) by omega)]
    omega

private theorem afterColumn {d p s j : Nat} (hs : 0 < s) (hj : j < d+p)
    (head : cursor d p s (j*s) = j) :
    cursor d p s ((j+1)*s) = if j+1 = d+p then s*(d+p) else j+1 := by
  have last := columnRun hj head (i := s-1) (by omega)
  have count : (s-1)*(d+p)+(d+p) = s*(d+p) := by
    rw [← Nat.succ_mul, show (s-1).succ = s by omega]
  rw [show (j+1)*s = j*s+(s-1)+1 by rw [Nat.succ_mul]; omega, cursor, last]
  simp only [nextRow, column (s-1) (d+p) j hj,
    if_neg (show ¬ (s-1)*(d+p)+j+(d+p) < s*(d+p) by omega)]
  split <;> split <;> omega

private theorem columnHead {d p s j : Nat} (hs : 0 < s) (hj : j < d+p) :
    cursor d p s (j*s) = j := by
  induction j with
  | zero => simp [cursor]
  | succ j ih =>
    rw [afterColumn hs (by omega) (ih (by omega)), if_neg (by omega)]

/-- Transposing the transmission order visits every signed index at the
ordinal given by its column and stripe. -/
theorem interleavedRow {d p s i j : Nat} (hi : i < s) (hj : j < d+p) :
    cursor d p s (j*s+i) = i*(d+p)+j :=
  columnRun hj (columnHead (by omega) hj) hi

/-- Every repair row follows all systematic rows across all stripes. -/
theorem parityRow {d p s i j : Nat} (hi : i < s) (hj : j < p) :
    cursor d p s (s*d+j*s+i) = i*(d+p)+d+j := by
  rw [Nat.mul_comm s d, ← Nat.add_mul, interleavedRow hi (by omega), Nat.add_assoc]

/-- The next index after the last parity row is the one-past-end sentinel. -/
theorem streamEnds {d p s : Nat} (hd : 0 < d) (hp : 0 < p) (hs : 0 < s) :
    cursor d p s (s*(d+p)) = s*(d+p) := by
  have last : d+p-1 < d+p := by omega
  have endColumn := afterColumn hs last (columnHead hs last)
  rw [Nat.sub_add_cancel (show 1 ≤ d+p by omega), if_pos rfl, Nat.mul_comm (d+p) s] at endColumn
  exact endColumn

theorem sentinelFixed (d p s : Nat) :
    nextRow d p s (s*(d+p)) = s*(d+p) := by
  simp only [nextRow, if_neg (Nat.not_lt.mpr (Nat.le_add_right _ _))]

private theorem ordinal_lt {i s stripes width : Nat} (hs : s < stripes) (hi : i < width) :
    i*stripes+s < stripes*width := by
  have bound := Nat.mul_le_mul_right stripes (show i+1 ≤ width from hi)
  rw [Nat.succ_mul, Nat.mul_comm width stripes] at bound
  omega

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
  obtain ⟨t, arrived⟩ := sent (i*g.stripes+s) (ordinal_lt hs inside)
  have emitted := interleavedRow (d := g.k) (p := g.width-g.k) (j := i) hs (by omega)
  rw [show g.k+(g.width-g.k) = g.width by omega] at emitted
  rw [emitted] at arrived
  have stripeEq : (s*g.width+i) / g.width = s := by
    rw [Nat.mul_comm s g.width, Nat.mul_add_div (by omega), Nat.div_eq_of_lt colBound, Nat.add_zero]
  have colEq := column s g.width i colBound
  simp only [chunkAt, stripeEq, colEq] at arrived
  exact ⟨colBound, t, _, arrived,
    ⟨rfl, rfl, rfl, hs, colBound, original.matchesRow s hs i colBound⟩, rfl, rfl⟩

/-- Rows of one stripe are separated by exactly one complete column of sends. -/
def sendOrdinal (g : Shape) (s i : Nat) : Nat := i*g.stripes + s

theorem sendOrdinal_lt {g : Shape} {s i}
    (hs : s < g.stripes) (hi : i < g.width) : sendOrdinal g s i < g.stripes*g.width :=
  ordinal_lt hs hi

theorem cursor_at_sendOrdinal {g : Shape} (hk : g.k ≤ g.width)
    {s i} (hs : s < g.stripes) (hi : i < g.width) :
    cursor g.k (g.width-g.k) g.stripes (sendOrdinal g s i) = s*g.width+i := by
  have width := Nat.add_sub_of_le hk
  simpa only [sendOrdinal, width] using
    (interleavedRow (d := g.k) (p := g.width-g.k) (j := i) hs (by omega))

-- After the first erased column, every later erasure in this stripe is at
-- least one full stride into the interval. Remove that stride and repeat.
private theorem spacedLossBound {stride s : Nat} {indices : List Nat}
    (ordered : indices.Pairwise (· < ·)) (start n : Nat)
    (inside : ∀ i ∈ indices, start ≤ i*stride+s ∧ i*stride+s < start+n*stride) :
    indices.length ≤ n := by
  induction indices generalizing start n with
  | nil => simp
  | cons a rest ih =>
    obtain ⟨first, later⟩ := List.pairwise_cons.mp ordered
    obtain ⟨left, right⟩ := inside a (by simp)
    cases n with
    | zero => simp at right; omega
    | succ n =>
      apply Nat.succ_le_succ
      apply ih later (start+stride)
      intro i hi
      have top := (inside i (by simp [hi])).2
      have jump := Nat.mul_le_mul_right stride (show a+1 ≤ i from first i hi)
      rw [Nat.succ_mul] at top jump
      omega

/-- A burst spanning at most parity × stripes consecutive row sends consumes
at most the per-stripe erasure budget required by bounded-loss repair. -/
theorem burstLossBound {g : Shape} {lost : Nat → Bool} {start len s : Nat}
    (hs : s < g.stripes) (bound : len ≤ (g.width-g.k)*g.stripes)
    (burst : ∀ t < g.stripes*g.width, lost t = true → start ≤ t ∧ t < start+len) :
    (List.range g.width).countP (fun i => lost (sendOrdinal g s i)) ≤ g.width-g.k := by
  rw [List.countP_eq_length_filter]
  apply spacedLossBound (stride := g.stripes) (s := s) (List.pairwise_lt_range.filter _) start
  intro i hi
  obtain ⟨mem, erased⟩ := List.mem_filter.mp hi
  obtain ⟨left, right⟩ := burst _ (sendOrdinal_lt hs (List.mem_range.mp mem)) erased
  exact ⟨left, Nat.lt_of_lt_of_le right (Nat.add_le_add_left bound _)⟩

/-- Each requester can lose different send ordinals. In each stripe at most
its parity count may be lost. The remaining sends reach a funded receiver
turn carrying the source's actual row. Delay, duplication and order are free. -/
def BoundedRowLoss (src : Source) (g : Shape) (rows : WordRows)
    (schedule : Nat → Progress.Turn) : Prop :=
  ∃ lost : Nat → Bool, ∀ s < g.stripes,
    (List.range g.width).countP (fun i => lost (sendOrdinal g s i)) ≤ g.width-g.k ∧
    ∀ i < g.width, lost (sendOrdinal g s i) = false → ∃ t, schedule t = .row
      (chunkAt src g rows (cursor g.k (g.width-g.k) g.stripes (sendOrdinal g s i))) true

/-- If every surviving send gets a funded turn, one burst within the
interleaver's span meets the delivery hypothesis for certified repair. -/
theorem boundedLossOfBurst {src g rows schedule} {lost : Nat → Bool} {start len : Nat}
    (bound : len ≤ (g.width-g.k)*g.stripes)
    (burst : ∀ t < g.stripes*g.width, lost t = true → start ≤ t ∧ t < start+len)
    (delivered : ∀ k < g.stripes*g.width, lost k = false → ∃ t, schedule t = .row
      (chunkAt src g rows (cursor g.k (g.width-g.k) g.stripes k)) true) :
    BoundedRowLoss src g rows schedule :=
  ⟨lost, fun _ hs => ⟨burstLossBound hs bound burst,
    fun _ hi => delivered _ (sendOrdinal_lt hs hi)⟩⟩

/-- Counting loss over the native sender's interleaved rows supplies the receiver's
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
  rw [cursor_at_sendOrdinal (Nat.le_of_lt layout.2) hs hi] at row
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
