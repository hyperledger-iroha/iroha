import Std

/-! §7.4 body durability at the kernel boundary: the `StoreBody` route,
`route(Execute)`, `Kernel::collect` on an `Executed` verdict, `body_resolved` in both
persistence completion arms, `bodies_applied`, the guard in `Kernel::send`, the
dissemination guard in `Kernel::effect` and `body_bound`. The verdict of a block
waits while a write of its body is queued or in flight. It reaches the Core when
the last such write is durable; when that write is refused for capacity or dropped
at a pruned height the Core receives `Cancelled` in its place, and a later
`Execute` of a refused block is answered `Cancelled` at once without running it
(re-review finding N6). Held verdicts are forgotten when the height is applied. No
proposal of, or Prepare vote for, a refused block leaves, and its rows are not
disseminated. `body_bound` names the latest queued write of a block's body, which a
proposal, Prepare vote or dissemination of that block then waits for in the barrier
(`DriverPipeline.routeBound`, re-review finding N5). Blocks, heights, sequence
numbers and events are opaque numbers; body write sequence numbers are distinct
(the persistence queue allocates them). That the Core routes `StoreBody` before
`Execute` for every block it may vote is a Core property outside this projection. -/
namespace Sumeragi.DriverBodyHold

structure State where
  /-- `body_writes`: (sequence, block, height) of each queued or in-flight body write. -/
  writes : List (Nat × Nat × Nat) := []
  /-- `unstored`: (block, height) of each body the store refused. -/
  unstored : List (Nat × Nat) := []
  /-- `awaiting_body`: (block, event) of each held verdict, in arrival order. -/
  awaiting : List (Nat × Nat) := []
  /-- The verdicts handed to the Core (`local`), in order. -/
  delivered : List (Nat × Nat) := []
  /-- The `Cancelled` answers handed to the Core in place of a verdict, in order. -/
  cancelled : List (Nat × Nat) := []
  deriving DecidableEq, Repr

def pending (s : State) (b : Nat) : Bool := s.writes.any (fun w => w.2.1 == b)
def refused (s : State) (b : Nat) : Bool := s.unstored.any (fun u => u.1 == b)

/-- `route(StoreBody)`: a body above the applied height is queued under `seq`. -/
def storeBody (s : State) (applied seq b h : Nat) : State :=
  if h > applied then {s with writes := s.writes ++ [(seq, b, h)]} else s

/-- `collect` on `Executed` of block `b`. -/
def executed (s : State) (b ev : Nat) : State :=
  if pending s b then {s with awaiting := s.awaiting ++ [(b, ev)]}
  else if refused s b then {s with cancelled := s.cancelled ++ [(b, ev)]}
  else {s with delivered := s.delivered ++ [(b, ev)]}

/-- `route(Execute)` of block `b`: a refused block is answered `Cancelled` at once and
not run (`false`); any other block goes to the executor (`true`). -/
def execute (s : State) (b ev : Nat) : State × Bool :=
  if refused s b then ({s with cancelled := s.cancelled ++ [(b, ev)]}, false) else (s, true)

/-- `body_resolved(seq, stored)`: the block and height of the resolved write. -/
def resolved (s : State) (seq : Nat) (stored : Bool) : State × Option (Nat × Nat) :=
  match s.writes.find? (fun w => w.1 == seq) with
  | none => (s, none)
  | some (_, b, h) =>
    let writes := s.writes.filter (fun w => w.1 != seq)
    if writes.any (fun w => w.2.1 == b) then ({s with writes}, some (b, h)) else
    let held := s.awaiting.filter (fun a => a.1 == b)
    ({s with writes, awaiting := s.awaiting.filter (fun a => a.1 != b),
             delivered := if stored then s.delivered ++ held else s.delivered,
             cancelled := if stored then s.cancelled else s.cancelled ++ held}, some (b, h))

/-- The `Ok` completion arm. -/
def completeOk (s : State) (seq : Nat) : State :=
  match resolved s seq true with
  | (t, some (b, _)) => {t with unstored := t.unstored.filter (fun u => u.1 != b)}
  | (t, none) => t

/-- The `Failure::Pruned` arm. -/
def completePruned (s : State) (seq : Nat) : State := (resolved s seq false).1

/-- The `Failure::Refused` arm. -/
def completeRefused (s : State) (seq : Nat) : State :=
  match resolved s seq false with
  | (t, some (b, h)) => {t with unstored := (b, h) :: t.unstored.filter (fun u => u.1 != b)}
  | (t, none) => t

/-- `bodies_applied(h)`. -/
def applied (s : State) (h : Nat) : State :=
  let dropped := (s.writes.filter (fun w => decide (w.2.2 ≤ h))).map (fun w => w.2.1)
  {s with writes := s.writes.filter (fun w => decide (w.2.2 > h)),
          awaiting := s.awaiting.filter (fun a => !dropped.contains a.1),
          unstored := s.unstored.filter (fun u => decide (u.2 > h))}

inductive Msg where
  | proposal (b : Nat)
  | prepare (b : Nat)
  | other
  deriving DecidableEq, Repr

def signedBlock : Msg → Option Nat
  | .proposal b | .prepare b => some b
  | .other => none

def signsUnstored (s : State) (msg : Msg) : Bool := (signedBlock msg).any (refused s)

/-- `body_bound` for block `b`: the latest of its queued body writes. -/
def bodyBound (s : State) (b : Nat) : Option Nat :=
  ((s.writes.filter (fun w => w.2.1 == b)).map (·.1)).max?

/-- The dissemination guard of `Kernel::effect`: the rows of a refused block stay. -/
def disseminate (s : State) (b : Nat) (out : List Nat) : List Nat :=
  if refused s b then out else out ++ [b]

/-- The guard of `Kernel::send` (recipient filtering is `DriverOutbox.send`). -/
def send (s : State) (msg : Msg) (out : List Msg) : List Msg :=
  if signsUnstored s msg then out else out ++ [msg]

def routeStoreBodyRust := "Action::StoreBody { block } => {
  let height = block.header().height;
  if height > self.exec.applied() {
    let block_hash = block.hash(&*self.hasher);
    let seq = self.persist.push(Write::Body(Box::new(block)));
    self.body_writes.insert(seq, (block_hash, height)); } }"

def bodyResolvedRust := "fn body_resolved(&mut self, seq: u64, stored: bool) -> Option<(Hash32, u64)> {
  let (block_hash, height) = self.body_writes.remove(&seq)?;
  if self.body_writes.values().any(|(other, _)| *other == block_hash) { return Some((block_hash, height)); }
  if let Some(events) = self.awaiting_body.remove(&block_hash) {
    if stored { self.local.extend(events); }
    else if !cfg!(all(test, sumeragi_core_mutation = \"HC825\")) { self.local.extend(events.into_iter().map(Self::cancelled)); } }
  Some((block_hash, height)) }"

def bodiesAppliedRust := "fn bodies_applied(&mut self, height: u64) {
  let mut dropped = Vec::new();
  self.body_writes.retain(|_, (block_hash, h)| {
    if *h <= height { dropped.push(*block_hash); } *h > height });
  for block_hash in dropped { self.awaiting_body.remove(&block_hash); }
  self.unstored.retain(|_, h| *h > height); }"

def signedBlockRust := "fn signed_block(&self, msg: &WireMessage) -> Option<Hash32> {
  match msg {
    WireMessage::Proposal(p) => Some(p.proposal.header.hash(&*self.hasher)),
    WireMessage::Vote(vote) if vote.kind == VoteKind::Prepare => Some(vote.block_hash),
    _ => None, } }"

def signsUnstoredRust := "fn signs_unstored(&self, msg: &WireMessage) -> bool {
  if self.unstored.is_empty() || cfg!(all(test, sumeragi_core_mutation = \"HC819\")) { return false; }
  self.signed_block(msg).is_some_and(|block_hash| self.unstored.contains_key(&block_hash)) }"

def bodyBoundRust := "fn body_bound(&self, action: &Action) -> Option<u64> {
  if self.body_writes.is_empty() || cfg!(all(test, sumeragi_core_mutation = \"HC823\")) { return None; }
  let block_hash = match action {
    Action::Send { msg, .. } | Action::Broadcast { msg, .. } => self.signed_block(msg)?,
    Action::DisseminatePayload { body, .. } => body.hash(&*self.hasher),
    _ => return None, };
  self.body_writes.iter().filter(|(_, (pending, _))| *pending == block_hash).map(|(seq, _)| *seq).max() }"

def refusedRowsRust := "fn refused_rows(&self, body: &AvailableBody) -> bool {
  !cfg!(all(test, sumeragi_core_mutation = \"HC824\")) && self.unstored.contains_key(&body.hash(&*self.hasher)) }"

def cancelledRust := "fn cancelled(event: Event) -> Event {
  match event {
    Event::Executed { block_hash, req, .. } => Event::Executed { block_hash, req, outcome: ExecOutcome::Cancelled, },
    other => other, } }"

def routeExecuteRust := "Action::Execute { block, req, certified, } => {
  let block_hash = block.hash(&*self.hasher);
  if self.unstored.contains_key(&block_hash) && !cfg!(all(test, sumeragi_core_mutation = \"HC825\")) {
    self.local.push_back(Event::Executed { block_hash, req, outcome: ExecOutcome::Cancelled, });
  } else { self.exec.execute(req, block_hash, block, certified); } }"

def rustRules : List (String × String) :=
  [("routeStoreBody", routeStoreBodyRust), ("bodyResolved", bodyResolvedRust),
   ("bodiesApplied", bodiesAppliedRust), ("signsUnstored", signsUnstoredRust),
   ("signedBlock", signedBlockRust), ("bodyBound", bodyBoundRust), ("refusedRows", refusedRowsRust),
   ("cancelledAnswer", cancelledRust), ("routeExecute", routeExecuteRust)]

theorem held_while_pending {s : State} {b : Nat} (ev : Nat) (busy : pending s b = true) :
    (executed s b ev).delivered = s.delivered ∧ (executed s b ev).awaiting = s.awaiting ++ [(b, ev)] := by
  simp [executed, busy]

theorem cancelled_when_refused {s : State} {b : Nat} (ev : Nat) (idle : pending s b = false)
    (gone : refused s b = true) : executed s b ev = {s with cancelled := s.cancelled ++ [(b, ev)]} := by
  simp [executed, idle, gone]

/-- A refused block is never run again: its `Execute` is answered `Cancelled`. -/
theorem refused_not_run {s : State} {b : Nat} (ev : Nat) (gone : refused s b = true) :
    execute s b ev = ({s with cancelled := s.cancelled ++ [(b, ev)]}, false) := by
  simp [execute, gone]

theorem delivered_when_free {s : State} {b : Nat} (ev : Nat) (idle : pending s b = false)
    (kept : refused s b = false) : (executed s b ev).delivered = s.delivered ++ [(b, ev)] := by
  simp [executed, idle, kept]

/-- When the last pending write of a block resolves, its held verdicts reach the
Core as they are if the write is durable and as `Cancelled` otherwise, and none of
them stays held. -/
theorem release_on_last {s : State} {seq b h : Nat} (stored : Bool)
    (found : s.writes.find? (fun w => w.1 == seq) = some (seq, b, h))
    (last : (s.writes.filter (fun w => w.1 != seq)).any (fun w => w.2.1 == b) = false) :
    (resolved s seq stored).1.delivered =
        (if stored then s.delivered ++ s.awaiting.filter (fun a => a.1 == b) else s.delivered) ∧
      (resolved s seq stored).1.cancelled =
        (if stored then s.cancelled else s.cancelled ++ s.awaiting.filter (fun a => a.1 == b)) ∧
      ∀ a ∈ (resolved s seq stored).1.awaiting, a.1 ≠ b := by
  simp only [resolved, found, last]
  refine ⟨rfl, rfl, ?_⟩
  intro a mem
  simp only [Bool.false_eq_true, ↓reduceIte, List.mem_filter, bne_iff_ne, ne_eq] at mem
  exact mem.2

/-- While another write of the block is pending, resolving one leaves its held
verdicts held. -/
theorem hold_on_other {s : State} {seq b h : Nat} (stored : Bool)
    (found : s.writes.find? (fun w => w.1 == seq) = some (seq, b, h))
    (other : (s.writes.filter (fun w => w.1 != seq)).any (fun w => w.2.1 == b) = true) :
    (resolved s seq stored).1.delivered = s.delivered ∧
      (resolved s seq stored).1.awaiting = s.awaiting := by
  simp [resolved, found, other]

/-- Body write sequence numbers are distinct, and every held verdict waits for
a body write of its block that is still queued or in flight: none is stranded. -/
structure Inv (s : State) : Prop where
  distinct : (s.writes.map (·.1)).Nodup
  held : ∀ a ∈ s.awaiting, pending s a.1 = true

private theorem unique_seq {ws : List (Nat × Nat × Nat)} (nd : (ws.map (·.1)).Nodup)
    {x y : Nat × Nat × Nat} (hx : x ∈ ws) (hy : y ∈ ws) (eq : x.1 = y.1) : x = y := by
  induction ws with
  | nil => simp at hx
  | cons w ws ih =>
    simp only [List.map_cons, List.nodup_cons, List.mem_map] at nd
    obtain ⟨fresh, rest⟩ := nd
    rcases List.mem_cons.mp hx with rfl | hx' <;> rcases List.mem_cons.mp hy with rfl | hy'
    · rfl
    · exact (fresh ⟨y, hy', eq.symm⟩).elim
    · exact (fresh ⟨x, hx', eq⟩).elim
    · exact ih rest hx' hy'

private theorem pending_iff (s : State) (n : Nat) :
    pending s n = true ↔ ∃ w ∈ s.writes, w.2.1 = n := by
  simp [pending]

theorem inv_empty : Inv {} := ⟨by simp, by simp⟩

theorem inv_storeBody {s : State} (inv : Inv s) (applied seq b h : Nat)
    (fresh : ∀ w ∈ s.writes, w.1 < seq) : Inv (storeBody s applied seq b h) := by
  unfold storeBody
  split
  · refine ⟨?_, ?_⟩
    · simp only [List.map_append, List.map_cons, List.map_nil]
      refine List.nodup_append.mpr ⟨inv.distinct, by simp, ?_⟩
      intro x hx y hy
      simp only [List.mem_singleton] at hy
      obtain ⟨w, wmem, rfl⟩ := List.mem_map.mp hx
      have := fresh w wmem
      omega
    · intro a mem
      obtain ⟨w, wmem, wb⟩ := (pending_iff _ _).mp (inv.held a mem)
      exact (pending_iff _ _).mpr ⟨w, List.mem_append_left _ wmem, wb⟩
  · exact inv

theorem inv_executed {s : State} (inv : Inv s) (b ev : Nat) : Inv (executed s b ev) := by
  unfold executed
  split
  · next busy =>
    refine ⟨inv.distinct, ?_⟩
    intro a mem
    simp only [List.mem_append, List.mem_singleton] at mem
    rcases mem with old | rfl
    · exact inv.held a old
    · exact busy
  · split
    · exact ⟨inv.distinct, inv.held⟩
    · exact ⟨inv.distinct, inv.held⟩

theorem inv_resolved {s : State} (inv : Inv s) (seq : Nat) (stored : Bool) :
    Inv (resolved s seq stored).1 := by
  cases found : s.writes.find? (fun w => w.1 == seq) with
  | none => simp only [resolved, found]; exact inv
  | some e =>
    obtain ⟨x, b, h⟩ := e
    have inA := List.mem_of_find?_eq_some found
    have hx : x = seq := by simpa using List.find?_some found
    subst hx
    have nd : ((s.writes.filter (fun w => w.1 != x)).map (·.1)).Nodup :=
      inv.distinct.sublist ((List.filter_sublist).map _)
    have survive {w : Nat × Nat × Nat} (wmem : w ∈ s.writes) (ne : w.1 ≠ x) :
        w ∈ s.writes.filter (fun w => w.1 != x) := by simp [wmem, ne]
    by_cases other : (s.writes.filter (fun w => w.1 != x)).any (fun w => w.2.1 == b) = true
    · simp only [resolved, found, other, ↓reduceIte]
      refine ⟨nd, ?_⟩
      intro a mem
      obtain ⟨w, wmem, wb⟩ := (pending_iff _ _).mp (inv.held a mem)
      by_cases same : w.1 = x
      · have := unique_seq inv.distinct wmem inA same
        subst this
        show pending _ a.1 = true
        rw [← wb]
        exact other
      · exact (pending_iff _ _).mpr ⟨w, survive wmem same, wb⟩
    · simp only [resolved, found, other, Bool.false_eq_true, ↓reduceIte]
      refine ⟨nd, ?_⟩
      intro a mem
      simp only [List.mem_filter, bne_iff_ne, ne_eq] at mem
      obtain ⟨w, wmem, wb⟩ := (pending_iff _ _).mp (inv.held a mem.1)
      by_cases same : w.1 = x
      · have := unique_seq inv.distinct wmem inA same
        subst this
        exact (mem.2 wb.symm).elim
      · exact (pending_iff _ _).mpr ⟨w, survive wmem same, wb⟩

private theorem inv_unstored {s : State} (inv : Inv s) (u : List (Nat × Nat)) :
    Inv {s with unstored := u} := ⟨inv.distinct, inv.held⟩

theorem inv_completeOk {s : State} (inv : Inv s) (seq : Nat) : Inv (completeOk s seq) := by
  unfold completeOk
  have r := inv_resolved inv seq true
  split
  · next t b h eq => rw [eq] at r; exact inv_unstored r _
  · next t eq => rw [eq] at r; exact r

theorem inv_completePruned {s : State} (inv : Inv s) (seq : Nat) : Inv (completePruned s seq) :=
  inv_resolved inv seq false

theorem inv_completeRefused {s : State} (inv : Inv s) (seq : Nat) : Inv (completeRefused s seq) := by
  unfold completeRefused
  have r := inv_resolved inv seq false
  split
  · next t b h eq => rw [eq] at r; exact inv_unstored r _
  · next t eq => rw [eq] at r; exact r

theorem inv_applied {s : State} (inv : Inv s) (h : Nat) : Inv (applied s h) := by
  refine ⟨inv.distinct.sublist ((List.filter_sublist).map _), ?_⟩
  intro a mem
  simp only [applied, List.mem_filter, Bool.not_eq_true']
    at mem
  obtain ⟨w, wmem, wb⟩ := (pending_iff _ _).mp (inv.held a mem.1)
  refine (pending_iff _ _).mpr ⟨w, ?_, wb⟩
  simp only [applied, List.mem_filter, decide_eq_true_eq]
  refine ⟨wmem, Nat.lt_of_not_le fun low => ?_⟩
  have hit : a.1 ∈ (s.writes.filter (fun w => decide (w.2.2 ≤ h))).map (fun w => w.2.1) :=
    List.mem_map.mpr ⟨w, by simp [wmem, low], wb⟩
  have := List.contains_iff_mem.mpr hit
  rw [mem.2] at this
  contradiction

theorem refused_never_sent {s : State} {b : Nat} (gone : refused s b = true) (out : List Msg) :
    send s (.proposal b) out = out ∧ send s (.prepare b) out = out := by
  simp [send, signsUnstored, signedBlock, Option.any, gone]

theorem other_sent (s : State) (out : List Msg) : send s .other out = out ++ [.other] := by
  simp [send, signsUnstored, signedBlock, Option.any]

/-- A schedule: one body write of block 7 in flight while its verdict arrives;
the verdict waits, a second block's verdict passes, and the durable completion
releases the held verdict. A refused body drops its verdict and blocks the
proposal and the Prepare vote of the block. -/
example :
    let s := storeBody {} 0 1 7 1
    let held := executed s 7 100
    let other := executed held 8 101
    let done := completeOk other 1
    let refusedBody := completeRefused other 1
    held.delivered = [] ∧ other.delivered = [(8, 101)] ∧
      done.delivered = [(8, 101), (7, 100)] ∧ done.awaiting = [] ∧
      refusedBody.delivered = [(8, 101)] ∧ refusedBody.awaiting = [] ∧
      (executed refusedBody 7 102).delivered = [(8, 101)] ∧
      send refusedBody (.proposal 7) [] = [] ∧ send refusedBody (.prepare 7) [] = [] ∧
      (applied refusedBody 1).unstored = [] := by decide

private theorem foldl_max_bound (as : List Nat) (a : Nat) :
    a ≤ as.foldl max a ∧ ∀ y ∈ as, y ≤ as.foldl max a := by
  induction as generalizing a with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨low, rest⟩ := ih (max a x)
    refine ⟨Nat.le_trans (Nat.le_max_left a x) low, ?_⟩
    intro y mem
    rcases List.mem_cons.mp mem with rfl | tail
    · exact Nat.le_trans (Nat.le_max_right a y) low
    · exact rest y tail

/-- `body_bound` covers every queued write of the block's body, so the effect that
follows it waits for all of them. -/
theorem bound_covers {s : State} {b : Nat} {w : Nat × Nat × Nat} (mem : w ∈ s.writes) (own : w.2.1 = b) :
    ∃ n, bodyBound s b = some n ∧ w.1 ≤ n := by
  have inList : w.1 ∈ (s.writes.filter (fun w => w.2.1 == b)).map (·.1) :=
    List.mem_map.mpr ⟨w, List.mem_filter.mpr ⟨mem, by simp [own]⟩, rfl⟩
  unfold bodyBound
  generalize ((s.writes.filter (fun w => w.2.1 == b)).map (·.1)) = l at inList ⊢
  cases l with
  | nil => simp at inList
  | cons a as =>
    refine ⟨as.foldl max a, rfl, ?_⟩
    rcases List.mem_cons.mp inList with eq | tail
    · rw [eq]; exact (foldl_max_bound as a).1
    · exact (foldl_max_bound as a).2 _ tail

/-- With no queued write of its body, nothing is awaited. -/
theorem bound_none {s : State} {b : Nat} (idle : pending s b = false) : bodyBound s b = none := by
  have empty : s.writes.filter (fun w => w.2.1 == b) = [] := by
    apply List.filter_eq_nil_iff.mpr
    intro w mem
    have := List.any_eq_false.mp idle w mem
    simpa using this
  simp [bodyBound, empty]

/-- The rows of a refused block are never disseminated. -/
theorem refused_rows_kept {s : State} {b : Nat} (gone : refused s b = true) (out : List Nat) :
    disseminate s b out = out := by simp [disseminate, gone]

end Sumeragi.DriverBodyHold
