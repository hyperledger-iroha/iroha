import Std

/-! FIFO persistence in the node driver's O2 path. The worker holds the payload
of the single in-flight write. The queue stores its sequence number. The model
keeps both together. The opaque queued record identity projects away
supplemental replay evidence added at dispatch. `PrepareReplay.dispatchPreserves`
shows that the reservation projection is unchanged. The worker retains the
complete dispatched record for storage or retry. Record keys
and body heights are the fields inspected by the queue. A successful
worker acknowledgement assumes the store made that exact write durable.
Sequence allocation requires room for Rust's `last_seq += 1`. Times fit u64
and failures saturate at u32::MAX. -/
namespace Sumeragi.DriverPersistence

structure Key where
  instanceId : Nat
  key : Nat
  deriving DecidableEq, Repr

inductive Write where
  | record (owner : Key) (contents : Nat)
  | body (height contents : Nat)
  | prune (height : Nat)
  /-- `Write::Release`, the lock-superseded release (§7.4 body durability): `push` keeps it. -/
  | release (height contents : Nat)
  deriving DecidableEq, Repr

structure Entry where
  seq : Nat
  write : Write
  deriving DecidableEq, Repr

abbrev Time := Fin (2^64)

structure Backoff where
  initial : Time
  max : Time
  deriving DecidableEq, Repr

structure Queue where
  backoff : Backoff
  last : Nat := 0
  waiting : List Entry := []
  flight : Option Entry := none
  failures : Nat := 0
  retryAt : Option Nat := none
  durable : Nat := 0
  deriving DecidableEq, Repr

def empty (backoff : Backoff) : Queue := {backoff}

def live (q : Queue) := q.flight.toList ++ q.waiting

private def maxTime := 2^64-1
private def shiftCap : Nat := 20
private def minimumDelay : Nat := 1

def delay (backoff : Backoff) (failures : Nat) :=
  min (min maxTime (max backoff.initial.val minimumDelay * 2^(min (failures-1) shiftCap)))
      (max backoff.max.val minimumDelay)

private inductive Compare where | equal | above | atMost | different
private def Compare.eval : Compare → Nat → Nat → Bool
  | .equal, x, y => x == y
  | .different, x, y => x != y
  | .above, x, y => decide (x > y)
  | .atMost, x, y => decide (x ≤ y)
private def Compare.token : Compare → String
  | .equal => "=="
  | .different => "!="
  | .above => ">"
  | .atMost => "<="

private def pruneTest := Compare.atMost
private def keepSequence := Compare.different
private def instanceTest := Compare.equal
private def keyTest := Compare.equal
private def waitTest := Compare.above
private def completionTest := Compare.equal

private def namesKey (k : Key) (e : Entry) : Bool :=
  match e.write with
  | .record r _ => instanceTest.eval r.instanceId k.instanceId && keyTest.eval r.key k.key
  | _ => false

def queuedRecord (q : Queue) (k : Key) : Option Nat :=
  (q.waiting.find? (namesKey k)).map Entry.seq

private def afterPrune (w : Write) (e : Entry) : Bool :=
  match w, e.write with
  | .prune h, .body b _ => !(pruneTest.eval b h)
  | _, _ => true

private def appendWrite (q : Queue) (keep : Entry → Bool) (w : Write) : Queue :=
  {q with last := q.last + 1, waiting := q.waiting.filter keep ++ [⟨q.last+1, w⟩]}

def push (q : Queue) (w : Write) : Queue := appendWrite q (afterPrune w) w

private def kept (old : Option Nat) (e : Entry) :=
  old.all (fun s => keepSequence.eval e.seq s)

def pushRecord (q : Queue) (k : Key) (contents : Nat) : Queue × Option Nat :=
  let old := queuedRecord q k
  (appendWrite q (kept old) (.record k contents), old)

def blocked (q : Queue) (now : Time) : Bool :=
  q.flight.isSome || q.retryAt.any (fun atTime => waitTest.eval atTime now.val)

def next (q : Queue) (now : Time) : Queue × Option Entry :=
  if blocked q now then (q, none) else
  match q.waiting with
  | [] => (q, none)
  | h :: t => ({q with waiting := t, flight := some h}, some h)

/-- Correlate a completion solely with the in-flight sequence, as the Rust
queue does. The worker supplies the matching payload on a genuine completion. -/
def accepted (q : Queue) (seq : Nat) : Option Entry :=
  q.flight.filter fun e => completionTest.eval e.seq seq

def done (q : Queue) (seq : Nat) : Queue :=
  match accepted q seq with
  | none => q
  | some _ => {q with flight := none, failures := 0, retryAt := none, durable := seq}

private def replacement (q : Queue) : Write → Option Nat
  | .record k _ => queuedRecord q k
  | _ => none

def failed (q : Queue) (seq : Nat) (w : Write) (now : Time) : Queue × Option (Nat × Nat) :=
  match accepted q seq with
  | none => (q, none)
  | some _ =>
    let failures := min (2^32-1) (q.failures+1)
    let stopped : Queue := { q with
      flight := none
      failures := failures
      retryAt := some (min maxTime (now.val + delay q.backoff failures))}
    match replacement q w with
    | some newer => (stopped, some (seq, newer))
    | none => ({stopped with waiting := ⟨seq,w⟩ :: q.waiting}, none)

def newRust := "pub fn new(backoff: Backoff) -> Self {
  Self { last_seq: 0, queue: VecDeque::new(), in_flight: None, failures: 0,
    retry_at: None, durable: 0, backoff, } }"

def delayRust := "pub fn delay(&self, failures: u32) -> Millis {
  let shift = failures.saturating_sub(1).min(" ++ toString shiftCap ++ ");
  self.initial.max(" ++ toString minimumDelay ++ ").saturating_mul(1 << shift).min(self.max.max(" ++
  toString minimumDelay ++ ")) }"

def pushRust := "pub fn push(&mut self, write: Write) -> u64 {
  if let Write::Prune(height) = &write {
    self.queue.retain(|(_, w)| !matches!(w, Write::Body(b) if b.header().height " ++ pruneTest.token ++ " *height));
  } self.last_seq += 1; self.queue.push_back((self.last_seq, write)); self.last_seq }"

def pushRecordRust := "pub fn push_record(&mut self, record: Box<SafetyRecord>) -> (u64, Option<u64>) {
  let superseded = self.queued_record(&record);
  if let Some(old) = superseded { self.queue.retain(|(seq, _)| *seq " ++ keepSequence.token ++ " old); }
  (self.push(Write::Record(record)), superseded) }"

def queuedRecordRust := "fn queued_record(&self, record: &SafetyRecord) -> Option<u64> {
  self.queue.iter().find_map(|(seq, w)| {
    matches!(w, Write::Record(r) if r.instance " ++ instanceTest.token ++ " record.instance && r.key " ++
  keyTest.token ++ " record.key).then_some(*seq) }) }"

def nextRust := "pub fn next(&mut self, now: Millis) -> Option<(u64, Write)> {
  if self.in_flight.is_some() || self.retry_at.is_some_and(|at| at " ++ waitTest.token ++ " now) { return None; }
  let (seq, write) = self.queue.pop_front()?; self.in_flight = Some(seq); Some((seq, write)) }"

def doneRust := "pub fn done(&mut self, seq: u64) -> u64 {
  if self.in_flight " ++ completionTest.token ++ " Some(seq) {
    self.in_flight = None; self.failures = 0; self.retry_at = None; self.durable = seq; }
  self.durable }"

def failedRust := "pub fn failed(&mut self, seq: u64, write: Write, now: Millis) -> Option<(u64, u64)> {
  if self.in_flight != Some(seq) { return None; } self.in_flight = None;
  self.failures = self.failures.saturating_add(1);
  self.retry_at = Some(now.saturating_add(self.backoff.delay(self.failures)));
  if let Write::Record(record) = &write && let Some(newer) = self.queued_record(record) {
    return Some((seq, newer)); } self.queue.push_front((seq, write)); None }"

def rustRules : List (String × String) :=
  [("queueNew", newRust), ("queuePush", pushRust), ("pushRecord", pushRecordRust),
   ("queuedRecord", queuedRecordRust), ("queueNext", nextRust), ("queueDone", doneRust),
   ("queueFailed", failedRust), ("backoffDelay", delayRust)]

/-- The queue's strictly increasing live sequence numbers lie between the
acknowledged watermark and the most recent allocation. -/
structure Ordered (q : Queue) : Prop where
  watermark : q.durable ≤ q.last
  increasing : (live q).Pairwise (fun a b => a.seq < b.seq)
  bounds : ∀ e ∈ live q, q.durable < e.seq ∧ e.seq ≤ q.last

theorem empty_ordered (b : Backoff) : Ordered (empty b) := by
  constructor <;> simp [empty, live]

private theorem append_ordered (q : Queue) (h : Ordered q) (keep : Entry → Bool) (w : Write) :
    Ordered (appendWrite q keep w) := by
  let keptEntries := q.flight.toList ++ q.waiting.filter keep
  have sub : keptEntries.Sublist (live q) := List.Sublist.append_left List.filter_sublist _
  have shape : live (appendWrite q keep w) = keptEntries ++ [⟨q.last+1,w⟩] := by
    simp [live, appendWrite, keptEntries, List.append_assoc]
  refine ⟨by exact Nat.le_trans h.watermark (Nat.le_succ _), ?_, ?_⟩
  · rw [shape, List.pairwise_append]
    refine ⟨h.increasing.sublist sub, by simp, ?_⟩
    intro e member f hit
    simp only [List.mem_singleton] at hit
    subst f
    exact Nat.lt_succ_of_le (h.bounds e (sub.subset member)).2
  · intro e member
    rw [shape, List.mem_append, List.mem_singleton] at member
    rcases member with kept | rfl
    · have hb := h.bounds e (sub.subset kept)
      exact ⟨hb.1, Nat.le_trans hb.2 (Nat.le_succ _)⟩
    · exact ⟨Nat.lt_succ_of_le h.watermark, Nat.le_refl _⟩

theorem next_shape (q : Queue) (now : Time) :
    live (next q now).1 = live q ∧ (next q now).1.durable = q.durable ∧
      (next q now).1.last = q.last := by
  simp only [next]
  split
  · simp
  next allow =>
    have idle : q.flight = none := by
      cases h : q.flight <;> simp_all [blocked]
    cases h : q.waiting <;> simp [live, idle, h]

theorem next_ordered (q : Queue) (h : Ordered q) (now : Time) : Ordered (next q now).1 := by
  obtain ⟨shape, d, l⟩ := next_shape q now
  exact ⟨d ▸ l ▸ h.watermark, shape ▸ h.increasing, d ▸ l ▸ shape ▸ h.bounds⟩

theorem accepted_iff (q : Queue) (seq : Nat) (e : Entry) :
    accepted q seq = some e ↔ q.flight = some e ∧ e.seq = seq := by
  cases f : q.flight <;> simp [accepted, f, Option.filter, completionTest, Compare.eval] <;>
    grind

theorem stale_done (q : Queue) (seq : Nat) (stale : q.flight.map Entry.seq ≠ some seq) :
    done q seq = q := by
  cases h : accepted q seq with
  | none => simp [done, h]
  | some e => obtain ⟨flight, eq⟩ := (accepted_iff ..).mp h; simp [flight, eq] at stale

theorem stale_failed (q : Queue) (seq : Nat) (w : Write) (now : Time)
    (stale : q.flight.map Entry.seq ≠ some seq) : failed q seq w now = (q, none) := by
  cases h : accepted q seq with
  | none => simp [failed, h]
  | some e => obtain ⟨flight, eq⟩ := (accepted_iff ..).mp h; simp [flight, eq] at stale

theorem done_ordered (q : Queue) (h : Ordered q) (seq : Nat) : Ordered (done q seq) := by
  cases ha : accepted q seq with
  | none => simpa [done, ha] using h
  | some e =>
    obtain ⟨flight, rfl⟩ := (accepted_iff ..).mp ha
    have bounds := h.bounds e (by simp [live, flight])
    have sorted := h.increasing
    simp [live, flight] at sorted
    simp only [done, ha]
    refine ⟨bounds.2, sorted.2, ?_⟩
    intro x member
    change x ∈ q.waiting at member
    exact ⟨sorted.1 x member, (h.bounds x (by simp [live, flight, member])).2⟩

/-- The failed operation is the one delivered to the worker, including its
exact payload. It is retried at the front unless a newer same-key record exists. -/
def ReturnedWrite (q : Queue) (seq : Nat) (w : Write) :=
  ∀ e, accepted q seq = some e → w = e.write

theorem failed_ordered (q : Queue) (h : Ordered q) (seq : Nat) (w : Write) (now : Time)
    (returned : ReturnedWrite q seq w) : Ordered (failed q seq w now).1 := by
  cases ha : accepted q seq with
  | none => simpa [failed, ha] using h
  | some e =>
    have content := returned e ha
    subst w
    obtain ⟨flight, rfl⟩ := (accepted_iff ..).mp ha
    have sorted := h.increasing
    simp [live, flight] at sorted
    cases hr : replacement q e.write with
    | none =>
      have shape : live (failed q e.seq e.write now).1 = live q := by
        simp [failed, ha, hr, live, flight]
      exact ⟨by simpa [failed, ha, hr] using h.watermark, shape ▸ h.increasing,
        by simpa only [failed, ha, hr, live, flight, Option.toList_some,
          List.singleton_append, Option.toList_none, List.nil_append] using h.bounds⟩
    | some _ =>
      refine ⟨by simpa [failed, ha, hr] using h.watermark, ?_, ?_⟩
      · simpa [failed, ha, hr, live] using sorted.2
      · intro x mem
        have inside : x ∈ q.waiting := by simpa [failed, ha, hr, live] using mem
        have got := h.bounds x (by simp [live, flight, inside])
        simpa [failed, ha, hr] using got

theorem queuedRecord_source (q : Queue) (k : Key) {seq : Nat}
    (found : queuedRecord q k = some seq) :
    ∃ contents, (⟨seq, .record k contents⟩ : Entry) ∈ q.waiting := by
  unfold queuedRecord at found
  cases hf : q.waiting.find? (namesKey k) with
  | none => simp [hf] at found
  | some e =>
    have mem := List.mem_of_find?_eq_some hf
    have hit := List.find?_some hf
    obtain ⟨s,w⟩ := e
    simp [hf] at found
    subst seq
    cases w with
    | record owner contents =>
      cases owner; cases k
      simp_all [namesKey, keyTest, instanceTest, Compare.eval]
      exact ⟨contents, mem⟩
    | body | prune | release => simp [namesKey] at hit

theorem failed_supersedes_same_key {q : Queue} (h : Ordered q) {seq newer : Nat} {w : Write}
    {now : Time} (redirected : (failed q seq w now).2 = some (seq,newer)) :
    ∃ k contents nextContents, w = .record k contents ∧ seq < newer ∧
      (⟨newer, .record k nextContents⟩ : Entry) ∈ q.waiting := by
  cases ha : accepted q seq with
  | none => simp [failed, ha] at redirected
  | some e =>
    obtain ⟨flight, eq⟩ := (accepted_iff ..).mp ha
    have sorted := h.increasing
    simp [live, flight, eq] at sorted
    cases w with
    | record k contents =>
      cases hr : queuedRecord q k with
      | none => simp [failed, ha, replacement, hr] at redirected
      | some n =>
        simp [failed, ha, replacement, hr] at redirected
        subst n
        obtain ⟨payload, mem⟩ := queuedRecord_source q k hr
        exact ⟨k, contents, payload, rfl, sorted.1 _ mem, mem⟩
    | body | prune | release => simp [failed, ha, replacement] at redirected

theorem push_ordered (q : Queue) (h : Ordered q) (w : Write) : Ordered (push q w) :=
  append_ordered q h _ _

theorem pushRecord_ordered (q : Queue) (h : Ordered q) (k : Key) (contents : Nat) :
    Ordered (pushRecord q k contents).1 := append_ordered q h _ _

theorem allocated_after_live {q : Queue} (h : Ordered q) {e : Entry} (pending : e ∈ live q)
    (w : Write) : e.seq < (push q w).last :=
  Nat.lt_succ_of_le (h.bounds e pending).2

theorem failed_watermark (q : Queue) (seq : Nat) (w : Write) (now : Time) :
    (failed q seq w now).1.durable = q.durable := by
  cases ha : accepted q seq <;> cases hr : replacement q w <;> simp [failed, ha, hr]

theorem done_advances_iff {q : Queue} (h : Ordered q) (seq : Nat) :
    q.durable < (done q seq).durable ↔ q.flight.map Entry.seq = some seq := by
  cases hf : q.flight with
  | none => simp [done, accepted, hf]
  | some e =>
    have above := (h.bounds e (by simp [live, hf])).1
    by_cases same : e.seq = seq
    · subst seq; simp [done, accepted, Option.filter, hf, completionTest, Compare.eval, above]
    · simp [done, accepted, Option.filter, hf, completionTest, Compare.eval, same]

theorem done_matching {q : Queue} {e : Entry} (flight : q.flight = some e) :
    (done q e.seq).durable = e.seq := by
  simp [done, accepted, Option.filter, flight, completionTest, Compare.eval]

theorem pushRecord_supersedes_same_key {q : Queue} (ordered : Ordered q) {k : Key}
    {contents old : Nat} (supersedes : (pushRecord q k contents).2 = some old) :
    (∃ previous, (⟨old, .record k previous⟩ : Entry) ∈ q.waiting) ∧
      old < (pushRecord q k contents).1.last ∧
      (⟨(pushRecord q k contents).1.last, .record k contents⟩ : Entry) ∈ (pushRecord q k contents).1.waiting := by
  have source := queuedRecord_source q k supersedes
  obtain ⟨previous, member⟩ := source
  refine ⟨⟨previous, member⟩, Nat.lt_succ_of_le ?_, ?_⟩
  · exact (ordered.bounds _ (List.mem_append_right _ member)).2
  · simp [pushRecord, appendWrite]

/-- Actual worker successes (newest first) give the receipt history. A failed
completion carries its original returned payload. A stale completion needs no
receipt. Raw push and record coalescing share the no-sequence-overflow premise. -/
inductive Trace (stored : Entry → Prop) : Queue → List Entry → Prop where
  | init (b) : Trace stored (empty b) []
  | push {q receipts} (prior : Trace stored q receipts) (w : Write) (room : q.last+1 < 2^64) :
      Trace stored (DriverPersistence.push q w) receipts
  | record {q receipts} (prior : Trace stored q receipts) (k : Key) (contents : Nat)
      (room : q.last+1 < 2^64) : Trace stored (pushRecord q k contents).1 receipts
  | poll {q receipts} (prior : Trace stored q receipts) (now : Time) :
      Trace stored (next q now).1 receipts
  | acknowledged {q receipts} (prior : Trace stored q receipts) (seq : Nat)
      (disk : ∀ e, accepted q seq = some e → stored e) :
      Trace stored (done q seq) ((accepted q seq).toList ++ receipts)
  | rejected {q receipts} (prior : Trace stored q receipts) (seq : Nat) (w : Write) (now : Time)
      (returned : ReturnedWrite q seq w) : Trace stored (failed q seq w now).1 receipts

structure Invariant (stored : Entry → Prop) (q : Queue) (receipts : List Entry) : Prop where
  ordered : Ordered q
  representable : q.last < 2^64
  latest : q.durable = (receipts.head?.map Entry.seq).getD 0
  authentic : ∀ e ∈ receipts, stored e
  receiptBound : ∀ e ∈ receipts, e.seq ≤ q.durable
  newestFirst : receipts.Pairwise (fun a b => b.seq < a.seq)

theorem valid {stored q receipts} (path : Trace stored q receipts) : Invariant stored q receipts := by
  induction path with
  | init b => exact ⟨empty_ordered _, by change 0 < 2^64; decide, rfl, by simp, by simp, by simp⟩
  | push prior w room ih => exact ⟨push_ordered _ ih.ordered _, room, ih.latest, ih.authentic, ih.receiptBound, ih.newestFirst⟩
  | record prior k contents room ih => exact ⟨pushRecord_ordered _ ih.ordered .., room, ih.latest, ih.authentic, ih.receiptBound, ih.newestFirst⟩
  | poll prior now ih =>
    obtain ⟨_, d, l⟩ := next_shape _ now
    exact ⟨next_ordered _ ih.ordered _, by rw [l]; exact ih.representable, d.trans ih.latest, ih.authentic, by rw [d]; exact ih.receiptBound, ih.newestFirst⟩
  | @acknowledged q receipts prior seq disk ih =>
    cases ha : accepted q seq with
    | none => simpa [done, ha] using ih
    | some e =>
      obtain ⟨flight, eq⟩ := (accepted_iff ..).mp ha
      have above := (ih.ordered.bounds e (by simp [live, flight])).1
      have ord := done_ordered q ih.ordered seq
      simp only [Option.toList_some, List.singleton_append]
      refine ⟨ord, by simpa [done, ha] using ih.representable, by simp [done, ha, eq], ?_, ?_, ?_⟩
      · intro x mem
        rcases List.mem_cons.mp mem with rfl | old
        · exact disk x ha
        · exact ih.authentic x old
      · intro x mem
        simp only [done, ha]
        rcases List.mem_cons.mp mem with rfl | old
        · exact Nat.le_of_eq eq
        · have := ih.receiptBound x old; omega
      · rw [List.pairwise_cons]
        exact ⟨fun x old => Nat.lt_of_le_of_lt (ih.receiptBound _ old) above, ih.newestFirst⟩
  | @rejected q receipts prior seq w now returned ih =>
    have d := failed_watermark q seq w now
    refine ⟨failed_ordered _ ih.ordered _ _ _ returned, ?_, d.trans ih.latest, ih.authentic,
      by rw [d]; exact ih.receiptBound, ih.newestFirst⟩
    cases ha : accepted q seq <;> cases hr : replacement q w <;>
      simpa [failed, ha, hr] using ih.representable

/-- No ack watermark overtakes a write that is still live, including a failed
head awaiting retry. A positive watermark always comes from a successful write
of that exact sequence and its worker-held payload. -/
theorem watermarkSource {stored q receipts} (path : Trace stored q receipts) :
    (∀ e ∈ live q, q.durable < e.seq) ∧
      (0 < q.durable → ∃ e, receipts.head? = some e ∧ e.seq = q.durable ∧ stored e) := by
  have inv := valid path
  refine ⟨fun e mem => (inv.ordered.bounds e mem).1, ?_⟩
  intro positive
  cases receipts with
  | nil => have zero := inv.latest; simp at zero; omega
  | cons e tail => exact ⟨e, rfl, inv.latest.symm, inv.authentic e (by simp)⟩

/-- A successful service cycle polls for a due write and acknowledges the
worker's one outstanding operation. Disk latency and delivery of the matching
completion are external. New enqueues can be interleaved using Trace. -/
def service (q : Queue) (now : Time) : Queue :=
  let polled := (next q now).1
  match polled.flight with
  | none => polled
  | some e => done polled e.seq

def due (q : Queue) (now : Time) := q.retryAt.all (fun t => decide (t ≤ now.val))

private theorem unblocked {q : Queue} {now : Time} (ready : due q now = true) (idle : q.flight = none) :
    blocked q now = false := by
  cases h : q.retryAt <;> simp_all [due, blocked, waitTest, Compare.eval]

theorem service_head {q : Queue} {now : Time} (ready : due q now = true) :
    live (service q now) = (live q).tail ∧ due (service q now) now = true ∧
      ∀ e, (live q).head? = some e → (service q now).durable = e.seq := by
  cases flight : q.flight with
  | some e =>
    have busy : blocked q now = true := by simp [blocked, flight]
    simp [service, next, busy, done, accepted, Option.filter, flight, completionTest, Compare.eval, live, due]
  | none =>
    have free := unblocked ready flight
    cases waiting : q.waiting with
    | nil => simp_all [service, next, live]
    | cons e tail =>
      simp [service, next, free, waiting, done, accepted, Option.filter, completionTest, Compare.eval, live, flight, due]

def serviceCycles (now : Time) : Nat → Queue → Queue
  | 0, q => q
  | n+1, q => serviceCycles now n (service q now)

/-- Under successful worker service, an initially due queue drains one live
write per cycle, with a finite bound even after earlier failures. -/
theorem drain (q : Queue) (now : Time) (ready : due q now = true) (n : Nat) :
    live (serviceCycles now n q) = (live q).drop n := by
  induction n generalizing q with
  | zero => simp [serviceCycles]
  | succ n ih =>
    obtain ⟨head, still, _⟩ := service_head ready
    rw [serviceCycles, ih (service q now) still, head]
    cases (live q) <;> simp

/-- A failed record in flight can redirect to a newer record of the same
key. The write for a different key is serviced first. The old sequence cannot
advance the watermark. The backoff boundary admits a retry at equality. -/
example :
    let k : Key := ⟨0, 7⟩
    let other : Key := ⟨1, 7⟩
    let first := (pushRecord (empty ⟨3,8⟩) k 10).1
    let flight := (next first 0).1
    let both := (pushRecord ((pushRecord flight other 20).1) k 30).1
    let err := failed both 1 (.record k 10) 5
    let second := next err.1 8
    err.2 = some (1,3) ∧ (done both 2).durable = 0 ∧
      (next err.1 7).2 = none ∧ second.2 = some ⟨2,.record other 20⟩ ∧
      (done second.1 2).durable = 2 ∧ (serviceCycles 8 2 err.1).durable = 3 := by decide

/-- Pruning removes eligible queued bodies while the in-flight body and safety
records remain. An ordinary failed write returns to the front without a
watermark change. -/
example :
    let q := push (empty ⟨1,2⟩) (.body 4 10)
    let flight := (next q 0).1
    let pending := push ((pushRecord (push flight (.body 4 20)) ⟨1,2⟩ 30).1) (.body 5 40)
    let pruned := push pending (.prune 4)
    let retry := (failed pruned 1 (.body 4 10) 0).1
    (live pruned).map Entry.seq = [1,3,4,5] ∧ retry.durable = 0 ∧
      (live retry).map Entry.seq = [1,3,4,5] ∧ (next retry 1).2 = some ⟨1,.body 4 10⟩ := by decide

theorem failed_last (q : Queue) (seq : Nat) (w : Write) (now : Time) :
    (failed q seq w now).1.last = q.last := by
  cases ha : accepted q seq <;> cases hr : replacement q w <;> simp [failed, ha, hr]

theorem failedPair {q : Queue} {seq old newer : Nat} {w : Write} {now : Time}
    (redirected : (failed q seq w now).2 = some (old,newer)) : old = seq := by
  cases ha : accepted q seq <;> cases hr : replacement q w <;> simp [failed, ha, hr] at redirected
  exact redirected.1.symm

theorem failedNewerBound {q : Queue} (h : Ordered q) {seq old newer : Nat} {w : Write}
    {now : Time} (redirected : (failed q seq w now).2 = some (old,newer)) : newer ≤ q.last := by
  obtain rfl := failedPair redirected
  obtain ⟨_, _, _, _, _, mem⟩ := failed_supersedes_same_key h redirected
  exact (h.bounds _ (List.mem_append_right _ mem)).2

/-- Witness for an original record queued at `origin`. The bound `limit`
follows the corresponding driver barrier tag as writes are superseded.
Receipts are newest first. Store contents of successive same-key records need
the separate Core reservation invariant. -/
def RecordCover (k : Key) (origin limit : Nat) (q : Queue) (receipts : List Entry) :=
  ∃ seq contents, origin ≤ seq ∧ seq ≤ limit ∧
    ((⟨seq,.record k contents⟩ : Entry) ∈ live q ∨ (⟨seq,.record k contents⟩ : Entry) ∈ receipts)

theorem coverInitial (q : Queue) (k : Key) (contents : Nat) (receipts : List Entry) :
    RecordCover k (q.last+1) (q.last+1) (pushRecord q k contents).1 receipts := by
  refine ⟨q.last+1, contents, Nat.le_refl _, Nat.le_refl _, Or.inl ?_⟩
  simp [pushRecord, appendWrite, live]

private theorem sameSequence {xs : List Entry}
    (sorted : xs.Pairwise (fun a b => a.seq < b.seq))
    {a b : Entry} (left : a ∈ xs) (right : b ∈ xs) (eq : a.seq = b.seq) : a = b := by
  induction xs with
  | nil => simp at left
  | cons head tail ih =>
    obtain ⟨first, rest⟩ := List.pairwise_cons.mp sorted
    rcases List.mem_cons.mp left with rfl | inA
    · rcases List.mem_cons.mp right with rfl | inB
      · rfl
      · have := first b inB; omega
    · rcases List.mem_cons.mp right with rfl | inB
      · have := first a inA; omega
      · exact ih rest inA inB

theorem coverPush {q k origin limit receipts} (cover : RecordCover k origin limit q receipts)
    (w : Write) : RecordCover k origin limit (push q w) receipts := by
  obtain ⟨n,c,lo,hi,whereIs⟩ := cover
  refine ⟨n,c,lo,hi,whereIs.imp_left ?_⟩
  intro liveBefore
  rcases List.mem_append.mp liveBefore with sent | waiting
  · exact List.mem_append_left _ sent
  · apply List.mem_append_right
    apply List.mem_append_left
    exact List.mem_filter.mpr ⟨waiting, by cases w <;> rfl⟩

theorem coverPushRecord {q k origin limit receipts} (ord : Ordered q)
    (cover : RecordCover k origin limit q receipts) (owner : Key) (contents : Nat)
    (nextLimit : Nat) (up : limit ≤ nextLimit)
    (redirect : ∀ old, (pushRecord q owner contents).2 = some old →
      old ≤ limit → q.last+1 ≤ nextLimit) :
    RecordCover k origin nextLimit (pushRecord q owner contents).1 receipts := by
  obtain ⟨n,c,lo,hi,whereIs⟩ := cover
  rcases whereIs with liveBefore | receipt
  · rcases List.mem_append.mp liveBefore with sent | waiting
    · exact ⟨n,c,lo,Nat.le_trans hi up, Or.inl (List.mem_append_left _ sent)⟩
    · by_cases remains : kept (queuedRecord q owner) ⟨n,.record k c⟩ = true
      · exact ⟨n,c,lo,Nat.le_trans hi up, Or.inl (List.mem_append_right _
          (List.mem_append_left _ (List.mem_filter.mpr ⟨waiting, remains⟩)))⟩
      · cases hr : queuedRecord q owner with
        | none => simp [kept, hr] at remains
        | some old =>
          simp [kept, hr, keepSequence, Compare.eval] at remains
          subst old
          obtain ⟨older, found⟩ := queuedRecord_source q owner hr
          have eq := sameSequence ord.increasing (List.mem_append_right q.flight.toList waiting)
            (List.mem_append_right q.flight.toList found) rfl
          have sameOwner : k = owner := by injection eq with _ w; injection w
          subst owner
          have prior : n ≤ q.last := (ord.bounds _ (List.mem_append_right _ waiting)).2
          refine ⟨q.last+1, contents, by omega, redirect n hr hi, Or.inl ?_⟩
          simp [live, pushRecord, appendWrite]
  · exact ⟨n,c,lo,Nat.le_trans hi up, Or.inr receipt⟩

theorem coverNext {q k origin limit receipts} (cover : RecordCover k origin limit q receipts)
    (now : Time) : RecordCover k origin limit (next q now).1 receipts := by
  simpa only [RecordCover, (next_shape q now).1] using cover

theorem coverDone {q k origin limit receipts} (cover : RecordCover k origin limit q receipts)
    (seq : Nat) :
    RecordCover k origin limit (done q seq) ((accepted q seq).toList ++ receipts) := by
  obtain ⟨n,c,lo,hi,whereIs⟩ := cover
  refine ⟨n,c,lo,hi,?_⟩
  rcases whereIs with liveBefore | receipt
  · cases ha : accepted q seq with
    | none => exact Or.inl (by simpa [done, ha] using liveBefore)
    | some e =>
      obtain ⟨flight, _⟩ := (accepted_iff ..).mp ha
      simp only [live, flight, Option.toList_some, List.singleton_append, List.mem_cons] at liveBefore
      rcases liveBefore with rfl | waiting
      · simp
      · exact Or.inl (by simpa [done, ha, live] using waiting)
  · exact Or.inr (List.mem_append_right _ receipt)

theorem coverFailed {q k origin limit receipts} (ord : Ordered q)
    (cover : RecordCover k origin limit q receipts) (seq : Nat) (w : Write) (now : Time)
    (returned : ReturnedWrite q seq w) (nextLimit : Nat) (up : limit ≤ nextLimit)
    (redirect : ∀ old newer, (failed q seq w now).2 = some (old,newer) →
      old ≤ limit → newer ≤ nextLimit) :
    RecordCover k origin nextLimit (failed q seq w now).1 receipts := by
  obtain ⟨n,c,lo,hi,whereIs⟩ := cover
  rcases whereIs with liveBefore | receipt
  · cases ha : accepted q seq with
    | none => exact ⟨n,c,lo,Nat.le_trans hi up, Or.inl (by simpa [failed, ha] using liveBefore)⟩
    | some e =>
      obtain ⟨flight, rfl⟩ := (accepted_iff ..).mp ha
      have content := returned e ha
      subst w
      cases hr : replacement q e.write with
      | none =>
        have sameLive : live (failed q e.seq e.write now).1 = live q := by
          simp [failed, ha, hr, live, flight]
        exact ⟨n,c,lo,Nat.le_trans hi up, Or.inl (sameLive ▸ liveBefore)⟩
      | some newer =>
        simp only [live, flight, Option.toList_some, List.singleton_append, List.mem_cons] at liveBefore
        rcases liveBefore with rfl | waiting
        · have red : (failed q n (.record k c) now).2 = some (n,newer) := by simp [failed, ha, hr]
          obtain ⟨owner,original,newContent,same,lt,mem⟩ := failed_supersedes_same_key ord red
          cases same
          exact ⟨newer,newContent,by omega,redirect n newer red hi,
            Or.inl (by simpa [failed, ha, hr, live] using mem)⟩
        · exact ⟨n,c,lo,Nat.le_trans hi up, Or.inl (by simpa [failed, ha, hr, live] using waiting)⟩
  · exact ⟨n,c,lo,Nat.le_trans hi up, Or.inr receipt⟩

theorem coverDurable {q k origin limit receipts} (ord : Ordered q)
    (cover : RecordCover k origin limit q receipts) (past : limit ≤ q.durable) :
    ∃ seq contents, origin ≤ seq ∧ seq ≤ limit ∧
      (⟨seq,.record k contents⟩ : Entry) ∈ receipts := by
  obtain ⟨n,c,lo,hi,current | receipt⟩ := cover
  · have above : q.durable < n := (ord.bounds _ current).1; omega
  · exact ⟨n,c,lo,hi,receipt⟩

/-- A matching failure schedules a retry at or before the configured (nonzero)
backoff cap. This includes saturated clock arithmetic and failure counters. -/
theorem retryDueBy {q : Queue} {seq : Nat} {e : Entry} (matchId : accepted q seq = some e)
    (w : Write) (failedAt servicedAt : Time)
    (elapsed : min (2^64-1) (failedAt.val + max q.backoff.max.val 1) ≤ servicedAt.val) :
    due (failed q seq w failedAt).1 servicedAt = true ∧
      blocked (failed q seq w failedAt).1 servicedAt = false := by
  have bound : delay q.backoff (min (2^32-1) (q.failures+1)) ≤ max q.backoff.max.val 1 :=
    Nat.min_le_right ..
  have ready : min maxTime (failedAt.val + delay q.backoff (min (2^32-1) (q.failures+1))) ≤ servicedAt.val := by
    unfold maxTime
    omega
  cases hr : replacement q w <;>
    simp [due, blocked, failed, matchId, hr, waitTest, Compare.eval, ready]

/-- Any number of prior failures is admitted. Once a due retry is serviced
successfully and later writes also succeed, the finite backlog at that retry
drains in at most its live length in worker cycles. -/
theorem drainAfterRetry {q : Queue} {seq : Nat} {e : Entry} (matchId : accepted q seq = some e)
    (w : Write) (failedAt servicedAt : Time)
    (elapsed : min (2^64-1) (failedAt.val + max q.backoff.max.val 1) ≤ servicedAt.val) :
    let retry := (failed q seq w failedAt).1
    live (serviceCycles servicedAt (live retry).length retry) = [] := by
  intro retry
  rw [drain retry servicedAt (retryDueBy matchId w failedAt servicedAt elapsed).1]
  simp

end Sumeragi.DriverPersistence
