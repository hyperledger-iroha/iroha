import Std

/-! FIFO persistence in the node driver's O2 path. The worker holds the payload
of the single in-flight write. The queue stores its sequence number. The model
keeps both together. Record and body contents are opaque identities. Their key
and height projections are the fields inspected by the queue. A successful
worker acknowledgement assumes the store made that exact write durable.
Sequence allocation requires room for Rust's `last_seq += 1`. Times fit u64
and failures saturate at u32::MAX. A failed body at or below the highest pruned
height is replaced, under its sequence number, by a prune of its height; a body
the store refused for capacity (`full`) is dropped. Both clear the backoff. -/
namespace Sumeragi.DriverPersistence

structure Key where
  instanceId : Nat
  key : Nat
  deriving DecidableEq, Repr

inductive Write where
  | record (owner : Key) (contents : Nat)
  | body (height contents : Nat)
  | prune (height : Nat)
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
  /-- The highest height of a prune queued so far (queued or performed). -/
  pruned : Nat := 0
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

private def pruneHeight : Write → Nat
  | .prune h => h
  | _ => 0

def push (q : Queue) (w : Write) : Queue :=
  {appendWrite q (afterPrune w) w with pruned := max q.pruned (pruneHeight w)}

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

/-- What the queue did with a failed write (Rust `Failure`). -/
inductive Failure where
  | retried
  | superseded (old newer : Nat)
  | pruned
  | refused
  | unknown
  deriving DecidableEq, Repr

/-- The barrier redirection a failure asks for. -/
def Failure.pair : Failure → Option (Nat × Nat)
  | .superseded old newer => some (old, newer)
  | _ => none

/-- A failed body at a pruned height leaves a prune of its height under its
sequence number at the head; a refused body leaves nothing. Otherwise none. -/
def bodyDrop (q : Queue) (seq : Nat) (w : Write) (full : Bool) : Option (List Entry × Failure) :=
  match w with
  | .body height _ =>
    if pruneTest.eval height q.pruned then some (⟨seq, .prune height⟩ :: q.waiting, .pruned)
    else if full then some (q.waiting, .refused) else none
  | _ => none

def failed (q : Queue) (seq : Nat) (w : Write) (full : Bool) (now : Time) : Queue × Failure :=
  match accepted q seq with
  | none => (q, .unknown)
  | some _ =>
    match bodyDrop q seq w full with
    | some (waiting, outcome) =>
      ({q with flight := none, failures := 0, retryAt := none, waiting := waiting}, outcome)
    | none =>
    let failures := min (2^32-1) (q.failures+1)
    let stopped : Queue := { q with
      flight := none
      failures := failures
      retryAt := some (min maxTime (now.val + delay q.backoff failures))}
    match replacement q w with
    | some newer => (stopped, .superseded seq newer)
    | none => ({stopped with waiting := ⟨seq,w⟩ :: q.waiting}, .retried)

def newRust := "pub fn new(backoff: Backoff) -> Self {
  Self { last_seq: 0, queue: VecDeque::new(), in_flight: None, failures: 0,
    retry_at: None, durable: 0, backoff, pruned: 0, } }"

def delayRust := "pub fn delay(&self, failures: u32) -> Millis {
  let shift = failures.saturating_sub(1).min(" ++ toString shiftCap ++ ");
  self.initial.max(" ++ toString minimumDelay ++ ").saturating_mul(1 << shift).min(self.max.max(" ++
  toString minimumDelay ++ ")) }"

def pushRust := "pub fn push(&mut self, write: Write) -> u64 {
  if let Write::Prune(height) = &write {
    self.pruned = self.pruned.max(*height);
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

def failedRust := "pub fn failed(&mut self, seq: u64, failed: Failed, now: Millis) -> Failure {
  if self.in_flight != Some(seq) { return Failure::Unknown; } self.in_flight = None;
  let Failed { write, full } = failed;
  if let Write::Body(body) = write {
    if body.header().height " ++ pruneTest.token ++ " self.pruned
        && !cfg!(all(test, sumeragi_core_mutation = \"HC817\")) {
      self.failures = 0; self.retry_at = None;
      if !cfg!(all(test, sumeragi_core_mutation = \"HC822\")) {
        self.queue.push_front((seq, Write::Prune(body.header().height))); }
      return Failure::Pruned; }
    if full && !cfg!(all(test, sumeragi_core_mutation = \"HC818\")) {
      self.failures = 0; self.retry_at = None; return Failure::Refused(body); }
    self.backoff_after_failure(now); self.queue.push_front((seq, Write::Body(body)));
    return Failure::Retried; }
  self.backoff_after_failure(now);
  if let Write::Record(record) = &write && let Some(newer) = self.queued_record(record) {
    return Failure::Superseded { old: seq, newer }; }
  self.queue.push_front((seq, write)); Failure::Retried }"

def backoffRust := "fn backoff_after_failure(&mut self, now: Millis) {
  self.failures = self.failures.saturating_add(1);
  self.retry_at = Some(now.saturating_add(self.backoff.delay(self.failures))); }"

def rustRules : List (String × String) :=
  [("queueNew", newRust), ("queuePush", pushRust), ("pushRecord", pushRecordRust),
   ("queuedRecord", queuedRecordRust), ("queueNext", nextRust), ("queueDone", doneRust),
   ("queueFailed", failedRust), ("queueBackoff", backoffRust), ("backoffDelay", delayRust)]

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

theorem stale_failed (q : Queue) (seq : Nat) (w : Write) (full : Bool) (now : Time)
    (stale : q.flight.map Entry.seq ≠ some seq) : failed q seq w full now = (q, .unknown) := by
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

theorem bodyDrop_shape {q : Queue} {seq : Nat} {w : Write} {full : Bool}
    {waiting : List Entry} {outcome : Failure}
    (hd : bodyDrop q seq w full = some (waiting, outcome)) :
    ∃ height contents, w = .body height contents ∧
      ((waiting = ⟨seq, .prune height⟩ :: q.waiting ∧ outcome = .pruned) ∨
        (waiting = q.waiting ∧ outcome = .refused)) := by
  unfold bodyDrop at hd
  split at hd
  next height contents =>
    refine ⟨height, contents, rfl, ?_⟩
    split at hd
    · simp only [Option.some.injEq, Prod.mk.injEq] at hd
      exact .inl ⟨hd.1.symm, hd.2.symm⟩
    · split at hd
      · simp only [Option.some.injEq, Prod.mk.injEq] at hd
        exact .inr ⟨hd.1.symm, hd.2.symm⟩
      · contradiction
  · contradiction

theorem bodyDrop_record {q : Queue} {seq : Nat} {k : Key} {c : Nat} {full : Bool} :
    bodyDrop q seq (.record k c) full = none := rfl

theorem failed_dropped {q : Queue} {seq : Nat} {e : Entry} {w : Write} {full : Bool} {now : Time}
    {waiting : List Entry} {outcome : Failure} (ha : accepted q seq = some e)
    (hd : bodyDrop q seq w full = some (waiting, outcome)) :
    failed q seq w full now =
      ({q with flight := none, failures := 0, retryAt := none, waiting := waiting}, outcome) := by
  simp [failed, ha, hd]

/-- Every write live after a failure was live before, except the prune that
replaces a failed body under its sequence number. -/
theorem failed_live_source {q : Queue} {seq : Nat} {w : Write} {full : Bool} {now : Time}
    (returned : ReturnedWrite q seq w) {x : Entry} (mem : x ∈ live (failed q seq w full now).1) :
    x ∈ live q ∨ ∃ height contents, w = .body height contents ∧ x = ⟨seq, .prune height⟩ := by
  cases ha : accepted q seq with
  | none => exact .inl (by simpa [failed, ha] using mem)
  | some e =>
    obtain ⟨flight, rfl⟩ := (accepted_iff ..).mp ha
    have content := returned e ha
    cases hd : bodyDrop q e.seq w full with
    | some r =>
      obtain ⟨waiting, outcome⟩ := r
      rw [failed_dropped ha hd] at mem
      obtain ⟨height, contents, hw, (⟨rfl, _⟩ | ⟨rfl, _⟩)⟩ := bodyDrop_shape hd
      · simp only [live, Option.toList_none, List.nil_append, List.mem_cons] at mem
        rcases mem with rfl | waiting
        · exact .inr ⟨height, contents, hw, rfl⟩
        · exact .inl (by simp [live, flight, waiting])
      · exact .inl (by simp_all [live])
    | none =>
      cases hr : replacement q w <;> simp_all [failed, live]

/-- A live write survives a failure, unless it is the failed write and the
failure dropped it (a body), replaced it (a body at a pruned height) or a newer
queued record of its key superseded it. -/
theorem failed_keeps {q : Queue} {seq : Nat} {w : Write} {full : Bool} {now : Time}
    (returned : ReturnedWrite q seq w) {x : Entry} (mem : x ∈ live q) :
    x ∈ live (failed q seq w full now).1 ∨ (x.seq = seq ∧ x.write = w ∧
      ((∃ waiting outcome, bodyDrop q seq w full = some (waiting, outcome)) ∨
        ∃ newer, (failed q seq w full now).2 = .superseded seq newer)) := by
  cases ha : accepted q seq with
  | none => exact .inl (by simpa [failed, ha] using mem)
  | some e =>
    obtain ⟨flight, rfl⟩ := (accepted_iff ..).mp ha
    have content := returned e ha
    simp only [live, flight, Option.toList_some, List.singleton_append, List.mem_cons] at mem
    cases hd : bodyDrop q e.seq w full with
    | some r =>
      obtain ⟨waiting, outcome⟩ := r
      rcases mem with rfl | queued
      · exact .inr ⟨rfl, content.symm, .inl ⟨waiting, outcome, rfl⟩⟩
      · left
        rw [failed_dropped ha hd]
        obtain ⟨_, _, _, (⟨rfl, _⟩ | ⟨rfl, _⟩)⟩ := bodyDrop_shape hd <;> simp [live, queued]
    | none =>
      cases hr : replacement q w with
      | none =>
        left
        rcases mem with rfl | queued <;> simp_all [failed, live]
      | some newer =>
        rcases mem with rfl | queued
        · exact .inr ⟨rfl, content.symm, .inr ⟨newer, by simp [failed, ha, hd, hr]⟩⟩
        · left; simp [failed, ha, hd, hr, live, queued]

/-- Only a write failing for capacity (`full`) is refused. -/
theorem failed_refused_full {q : Queue} {seq : Nat} {w : Write} {full : Bool} {now : Time}
    (hf : (failed q seq w full now).2 = .refused) : full = true := by
  cases ha : accepted q seq with
  | none => simp [failed, ha] at hf
  | some e =>
    cases hd : bodyDrop q seq w full with
    | some r =>
      obtain ⟨waiting, outcome⟩ := r
      rw [failed_dropped ha hd] at hf
      subst hf
      cases full
      · cases w <;> simp [bodyDrop] at hd
      · rfl
    | none => cases hr : replacement q w <;> simp [failed, ha, hd, hr] at hf

/-- After a capacity refusal every live write is newer than the refused one. -/
theorem failed_refused_above {q : Queue} (h : Ordered q) {seq : Nat} {w : Write} {full : Bool}
    {now : Time} (hf : (failed q seq w full now).2 = .refused) :
    ∀ x ∈ live (failed q seq w full now).1, seq < x.seq := by
  cases ha : accepted q seq with
  | none => simp [failed, ha] at hf
  | some e =>
    obtain ⟨flight, rfl⟩ := (accepted_iff ..).mp ha
    have order := h.increasing
    simp only [live, flight, Option.toList_some, List.singleton_append, List.pairwise_cons] at order
    cases hd : bodyDrop q e.seq w full with
    | some r =>
      obtain ⟨waiting, outcome⟩ := r
      rw [failed_dropped ha hd] at hf ⊢
      obtain ⟨_, _, _, (⟨_, rfl⟩ | ⟨rfl, _⟩)⟩ := bodyDrop_shape hd
      · simp at hf
      · intro x mem
        simp only [live, Option.toList_none, List.nil_append] at mem
        exact order.1 x mem
    | none =>
      cases hr : replacement q w <;> simp [failed, ha, hd, hr] at hf

theorem failed_ordered (q : Queue) (h : Ordered q) (seq : Nat) (w : Write) (full : Bool) (now : Time)
    (returned : ReturnedWrite q seq w) : Ordered (failed q seq w full now).1 := by
  cases ha : accepted q seq with
  | none => simpa [failed, ha] using h
  | some e =>
    have content := returned e ha
    subst w
    obtain ⟨flight, rfl⟩ := (accepted_iff ..).mp ha
    have sorted := h.increasing
    simp [live, flight] at sorted
    cases hd : bodyDrop q e.seq e.write full with
    | some r =>
      obtain ⟨waiting, outcome⟩ := r
      rw [failed_dropped ha hd]
      obtain ⟨height, _, _, (⟨rfl, _⟩ | ⟨rfl, _⟩)⟩ := bodyDrop_shape hd
      · refine ⟨h.watermark, ?_, ?_⟩
        · simpa [live] using sorted
        · intro x mem
          simp only [live, Option.toList_none, List.nil_append, List.mem_cons] at mem
          rcases mem with rfl | queued
          · exact h.bounds e (by simp [live, flight])
          · exact h.bounds x (by simp [live, flight, queued])
      · refine ⟨h.watermark, by simpa [live] using sorted.2, ?_⟩
        intro x mem
        simp only [live, Option.toList_none, List.nil_append] at mem
        exact h.bounds x (by simp [live, flight, mem])
    | none =>
    cases hr : replacement q e.write with
    | none =>
      have shape : live (failed q e.seq e.write full now).1 = live q := by
        simp [failed, ha, hd, hr, live, flight]
      exact ⟨by simpa [failed, ha, hd, hr] using h.watermark, shape ▸ h.increasing,
        shape ▸ by simpa [failed, ha, hd, hr] using h.bounds⟩
    | some _ =>
      refine ⟨by simpa [failed, ha, hd, hr] using h.watermark, ?_, ?_⟩
      · simpa [failed, ha, hd, hr, live] using sorted.2
      · intro x mem
        have inside : x ∈ q.waiting := by simpa [failed, ha, hd, hr, live] using mem
        have got := h.bounds x (by simp [live, flight, inside])
        simpa [failed, ha, hd, hr] using got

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
    | body | prune => simp [namesKey] at hit

theorem failed_supersedes_same_key {q : Queue} (h : Ordered q) {seq newer : Nat} {w : Write}
    {full : Bool} {now : Time} (redirected : (failed q seq w full now).2.pair = some (seq,newer)) :
    ∃ k contents nextContents, w = .record k contents ∧ seq < newer ∧
      (⟨newer, .record k nextContents⟩ : Entry) ∈ q.waiting := by
  cases ha : accepted q seq with
  | none => simp [failed, ha, Failure.pair] at redirected
  | some e =>
    obtain ⟨flight, eq⟩ := (accepted_iff ..).mp ha
    have sorted := h.increasing
    simp [live, flight, eq] at sorted
    cases w with
    | record k contents =>
      cases hr : queuedRecord q k with
      | none => simp [failed, ha, bodyDrop, replacement, hr, Failure.pair] at redirected
      | some n =>
        simp [failed, ha, bodyDrop, replacement, hr, Failure.pair] at redirected
        subst n
        obtain ⟨payload, mem⟩ := queuedRecord_source q k hr
        exact ⟨k, contents, payload, rfl, sorted.1 _ mem, mem⟩
    | body height contents =>
      cases hd : bodyDrop q seq (.body height contents) full with
      | some r =>
        obtain ⟨waiting, outcome⟩ := r
        rw [failed_dropped ha hd] at redirected
        obtain ⟨_, _, _, (⟨_, rfl⟩ | ⟨_, rfl⟩)⟩ := bodyDrop_shape hd <;> simp [Failure.pair] at redirected
      | none => simp [failed, ha, hd, replacement, Failure.pair] at redirected
    | prune => simp [failed, ha, bodyDrop, replacement, Failure.pair] at redirected

theorem push_ordered (q : Queue) (h : Ordered q) (w : Write) : Ordered (push q w) :=
  have o := append_ordered q h (afterPrune w) w
  ⟨o.watermark, o.increasing, o.bounds⟩

theorem pushRecord_ordered (q : Queue) (h : Ordered q) (k : Key) (contents : Nat) :
    Ordered (pushRecord q k contents).1 := append_ordered q h _ _

theorem allocated_after_live {q : Queue} (h : Ordered q) {e : Entry} (pending : e ∈ live q)
    (w : Write) : e.seq < (push q w).last :=
  Nat.lt_succ_of_le (h.bounds e pending).2

private theorem failed_fields (q : Queue) (seq : Nat) (w : Write) (full : Bool) (now : Time) :
    (failed q seq w full now).1.durable = q.durable ∧ (failed q seq w full now).1.last = q.last ∧
      (failed q seq w full now).1.pruned = q.pruned ∧ (failed q seq w full now).1.backoff = q.backoff := by
  cases ha : accepted q seq with
  | none => simp [failed, ha]
  | some e =>
    cases hd : bodyDrop q seq w full with
    | some r => obtain ⟨waiting, outcome⟩ := r; simp [failed_dropped ha hd]
    | none => cases hr : replacement q w <;> simp [failed, ha, hd, hr]

theorem failed_watermark (q : Queue) (seq : Nat) (w : Write) (full : Bool) (now : Time) :
    (failed q seq w full now).1.durable = q.durable := (failed_fields ..).1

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
  | rejected {q receipts} (prior : Trace stored q receipts) (seq : Nat) (w : Write) (full : Bool)
      (now : Time) (returned : ReturnedWrite q seq w) : Trace stored (failed q seq w full now).1 receipts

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
  | @rejected q receipts prior seq w full now returned ih =>
    have d := failed_watermark q seq w full now
    refine ⟨failed_ordered _ ih.ordered _ _ _ _ returned, ?_, d.trans ih.latest, ih.authentic,
      by rw [d]; exact ih.receiptBound, ih.newestFirst⟩
    rw [(failed_fields q seq w full now).2.1]
    exact ih.representable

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
    let err := failed both 1 (.record k 10) false 5
    let second := next err.1 8
    err.2 = .superseded 1 3 ∧ (done both 2).durable = 0 ∧
      (next err.1 7).2 = none ∧ second.2 = some ⟨2,.record other 20⟩ ∧
      (done second.1 2).durable = 2 ∧ (serviceCycles 8 2 err.1).durable = 3 := by decide

/-- Pruning removes eligible queued bodies while the in-flight body and safety
records remain. The in-flight body of the pruned height that then fails is
replaced, under its sequence number, by a prune of its height, with no backoff
and no watermark change; the body of the next height behind it waits. -/
example :
    let q := push (empty ⟨1,2⟩) (.body 4 10)
    let flight := (next q 0).1
    let pending := push ((pushRecord (push flight (.body 4 20)) ⟨1,2⟩ 30).1) (.body 5 40)
    let pruned := push pending (.prune 4)
    let retry := failed pruned 1 (.body 4 10) false 0
    (live pruned).map Entry.seq = [1,3,4,5] ∧ retry.1.durable = 0 ∧ retry.2 = .pruned ∧
      (live retry.1).map Entry.seq = [1,3,4,5] ∧ (next retry.1 0).2 = some ⟨1,.prune 4⟩ := by decide

/-- A body above every pruned height that fails for an I/O fault returns to the
front after a backoff; one the store refused for capacity is dropped, and the
record behind it is next, with no backoff. -/
example :
    let q := (pushRecord (push (empty ⟨1,2⟩) (.body 4 10)) ⟨1,2⟩ 30).1
    let flight := (next q 0).1
    let retry := failed flight 1 (.body 4 10) false 0
    let refused := failed flight 1 (.body 4 10) true 0
    retry.2 = .retried ∧ (next retry.1 0).2 = none ∧ (next retry.1 1).2 = some ⟨1,.body 4 10⟩ ∧
      refused.2 = .refused ∧ (next refused.1 0).2 = some ⟨2,.record ⟨1,2⟩ 30⟩ ∧
      refused.1.durable = 0 := by decide

theorem failed_last (q : Queue) (seq : Nat) (w : Write) (full : Bool) (now : Time) :
    (failed q seq w full now).1.last = q.last := (failed_fields ..).2.1

theorem failedPair {q : Queue} {seq old newer : Nat} {w : Write} {full : Bool} {now : Time}
    (redirected : (failed q seq w full now).2.pair = some (old,newer)) : old = seq := by
  cases ha : accepted q seq with
  | none => simp [failed, ha, Failure.pair] at redirected
  | some e =>
    cases hd : bodyDrop q seq w full with
    | some r =>
      obtain ⟨waiting, outcome⟩ := r
      rw [failed_dropped ha hd] at redirected
      obtain ⟨_, _, _, (⟨_, rfl⟩ | ⟨_, rfl⟩)⟩ := bodyDrop_shape hd <;> simp [Failure.pair] at redirected
    | none =>
      cases hr : replacement q w <;> simp [failed, ha, hd, hr, Failure.pair] at redirected
      exact redirected.1.symm

theorem failedNewerBound {q : Queue} (h : Ordered q) {seq old newer : Nat} {w : Write}
    {full : Bool} {now : Time} (redirected : (failed q seq w full now).2.pair = some (old,newer)) :
    newer ≤ q.last := by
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

theorem push_keeps_record {q : Queue} {e : Entry} {k : Key} {c : Nat} (mem : e ∈ live q)
    (record : e.write = .record k c) (w : Write) : e ∈ live (push q w) := by
  rcases List.mem_append.mp mem with sent | waiting
  · exact List.mem_append_left _ sent
  · apply List.mem_append_right
    apply List.mem_append_left
    exact List.mem_filter.mpr ⟨waiting, by cases w <;> simp [afterPrune, record]⟩

theorem push_live (q : Queue) (w : Write) : (⟨q.last+1, w⟩ : Entry) ∈ live (push q w) := by
  simp [live, push, appendWrite]

theorem pushRecord_live (q : Queue) (k : Key) (c : Nat) :
    (⟨q.last+1, .record k c⟩ : Entry) ∈ live (pushRecord q k c).1 := by
  simp [live, pushRecord, appendWrite]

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
    (cover : RecordCover k origin limit q receipts) (seq : Nat) (w : Write) (full : Bool) (now : Time)
    (returned : ReturnedWrite q seq w) (nextLimit : Nat) (up : limit ≤ nextLimit)
    (redirect : ∀ old newer, (failed q seq w full now).2.pair = some (old,newer) →
      old ≤ limit → newer ≤ nextLimit) :
    RecordCover k origin nextLimit (failed q seq w full now).1 receipts := by
  obtain ⟨n,c,lo,hi,whereIs⟩ := cover
  rcases whereIs with liveBefore | receipt
  · rcases failed_keeps (full := full) (now := now) returned liveBefore with stays | ⟨same, hw, gone⟩
    · exact ⟨n,c,lo,Nat.le_trans hi up, Or.inl stays⟩
    · change n = seq at same
      change Write.record k c = w at hw
      subst same hw
      rcases gone with ⟨_, _, hd⟩ | ⟨newer, hs⟩
      · simp [bodyDrop_record] at hd
      · have red : (failed q n (.record k c) full now).2.pair = some (n,newer) := by
          simp [hs, Failure.pair]
        obtain ⟨owner,original,newContent,same,lt,mem⟩ := failed_supersedes_same_key ord red
        cases same
        rcases failed_keeps (full := full) (now := now) returned
            (List.mem_append_right q.flight.toList mem) with after | ⟨eq, _⟩
        · exact ⟨newer,newContent,by omega,redirect n newer red hi, Or.inl after⟩
        · change newer = n at eq; omega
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
    (w : Write) (full : Bool) (failedAt servicedAt : Time)
    (elapsed : min (2^64-1) (failedAt.val + max q.backoff.max.val 1) ≤ servicedAt.val) :
    due (failed q seq w full failedAt).1 servicedAt = true ∧
      blocked (failed q seq w full failedAt).1 servicedAt = false := by
  have bound : delay q.backoff (min (2^32-1) (q.failures+1)) ≤ max q.backoff.max.val 1 :=
    Nat.min_le_right ..
  have ready : min maxTime (failedAt.val + delay q.backoff (min (2^32-1) (q.failures+1))) ≤ servicedAt.val := by
    unfold maxTime
    omega
  cases hd : bodyDrop q seq w full with
  | some r =>
    obtain ⟨waiting, outcome⟩ := r
    simp [failed_dropped matchId hd, due, blocked]
  | none =>
    cases hr : replacement q w <;>
      simp [due, blocked, failed, matchId, hd, hr, waitTest, Compare.eval, ready]

/-- Any number of prior failures is admitted. Once a due retry is serviced
successfully and later writes also succeed, the finite backlog at that retry
drains in at most its live length in worker cycles. -/
theorem drainAfterRetry {q : Queue} {seq : Nat} {e : Entry} (matchId : accepted q seq = some e)
    (w : Write) (full : Bool) (failedAt servicedAt : Time)
    (elapsed : min (2^64-1) (failedAt.val + max q.backoff.max.val 1) ≤ servicedAt.val) :
    let retry := (failed q seq w full failedAt).1
    live (serviceCycles servicedAt (live retry).length retry) = [] := by
  intro retry
  rw [drain retry servicedAt (retryDueBy matchId w full failedAt servicedAt elapsed).1]
  simp

end Sumeragi.DriverPersistence
