import Sumeragi.DriverVoteFrame
import Sumeragi.DriverTick

/-! Receive a decoded control vote at a node. A list represents the FIFO order
within each (class, authenticated peer) queue. Only relative order within
each such queue is observable. The peer identifiers preserve PublicKey order. -/
namespace Sumeragi.VoteIngress
open DriverVoteFrame (Class)

inductive Payload (P : Type) where
  | vote (v : P)
  | status (id : Nat)
  | other (id : Nat)
  deriving DecidableEq, Repr

structure Entry (P : Type) where
  peer : Nat
  cls : Class
  payload : Payload P
  deriving DecidableEq

structure Queue (P : Type) where
  rows : List (Entry P) := []
  cursor : Class → Option Nat := fun _ => none
  sinceBulk : Nat := 0
  sinceProposal : Nat := 0

def Envelope (peer : Nat) (v : P) : Entry P := ⟨peer,.control,.vote v⟩

private def inLane (peer : Nat) (e : Entry P) := e.cls == .control && e.peer == peer
private def evictable (peer : Nat) (e : Entry P) :=
  inLane peer e && (match e.payload with | .status _ => false | _ => true)

/-- Inserting a vote never takes the status-replacement branch of Lane::push.
A full peer queue evicts its oldest non-Status, if one exists. -/
def pushVote (q : Queue P) (cap peer : Nat) (v : P) : Queue P :=
  let rows := if (q.rows.filter (inLane peer)).length ≥ max cap 1 then
    q.rows.eraseP (evictable peer) else q.rows
  {q with rows := rows ++ [Envelope peer v]}

structure Admission where
  gateOpen : Bool
  alive : Bool
  lockAcquired : Bool
  stillOpen : Bool
  stillAlive : Bool
  own : List Nat
  instanceId : Nat
  cap : Nat

/-- The frame decoder is the production codec boundary. Its output here is the
Vote variant. Fixed-size votes carry no separately budgeted availability bytes.
The gate may close after decoding or after the optimistic alive check. -/
def admitFrame (decode : List UInt8 → Option P) (instanceOf : P → Nat)
    (wireGateOpen : Bool) (a : Admission) (peer : Nat) (bytes : List UInt8) (q : Queue P) :
    Option (Queue P) := do
  guard wireGateOpen
  let v ← decode bytes
  guard (a.gateOpen && a.alive && instanceOf v == a.instanceId && !a.own.contains peer)
  guard (a.lockAcquired && a.stillOpen && a.stillAlive)
  return pushVote q a.cap peer v

theorem admission_iff {decode : List UInt8 → Option P} {instanceOf wireGateOpen a peer bytes q q'} :
    admitFrame decode instanceOf wireGateOpen a peer bytes q = some q' ↔
      wireGateOpen = true ∧ ∃ v, decode bytes = some v ∧ a.gateOpen = true ∧ a.alive = true ∧
        instanceOf v = a.instanceId ∧ peer ∉ a.own ∧ a.lockAcquired = true ∧
        a.stillOpen = true ∧ a.stillAlive = true ∧ pushVote q a.cap peer v = q' := by
  cases h : decode bytes <;> cases wireGateOpen <;>
    simp [admitFrame, h, guard, Option.bind_eq_some_iff, and_assoc]

private def proposalEvery : Nat := 9

private def bulkTurn (q : Queue P) (every : Nat) : Bool :=
  min (q.sinceBulk + 1) (2^32 - 1) ≥ max every 1 && q.rows.any (·.cls == .bulk)

private def proposalTurn (q : Queue P) : Bool :=
  min (q.sinceProposal + 1) (2^32 - 1) ≥ proposalEvery && q.rows.any (·.cls == .proposal)

private def classOrder (bulk proposal : Bool) : List Class :=
  if bulk then [.bulk,.control,.proposal]
  else if proposal then [.proposal,.control,.bulk]
  else [.control,.proposal,.bulk]

/-- An ordinal rank combining Ingress::pop's class order, the strict successor
of the peer cursor (with wraparound), and BTreeMap key order. A tie retains
the first element, exactly the selected peer's front message. -/
private def rank (q : Queue P) (bulkEvery : Nat) (e : Entry P) : Nat × Nat × Nat :=
  let priority := (classOrder (bulkTurn q bulkEvery) (proposalTurn q)).idxOf e.cls
  let wrap := match q.cursor e.cls with
    | none => 0
    | some last => if last < e.peer then 0 else 1
  (priority,wrap,e.peer)

private def less (a b : Nat × Nat × Nat) :=
  a.1 < b.1 || (a.1 == b.1 && (a.2.1 < b.2.1 || (a.2.1 == b.2.1 && a.2.2 < b.2.2)))

private def next (rankOf : Entry P → Nat × Nat × Nat) (first : Entry P) (rest : List (Entry P)) :=
  rest.foldl (fun best e => if less (rankOf e) (rankOf best) then e else best) first

private theorem next_mem (f : Entry P → Nat × Nat × Nat) (a : Entry P) (xs : List (Entry P)) :
    next f a xs ∈ a :: xs := by
  induction xs generalizing a with
  | nil => simp [next]
  | cons b bs ih =>
    change next f (if less (f b) (f a) then b else a) bs ∈ a :: b :: bs
    split
    · exact List.mem_cons_of_mem a (ih b)
    · rcases List.mem_cons.mp (ih a) with h | h
      · exact List.mem_cons.mpr (.inl h)
      · exact List.mem_cons.mpr (.inr (List.mem_cons_of_mem b h))

private def afterPop [DecidableEq P] (q : Queue P) (e : Entry P) : Queue P :=
  {rows := q.rows.erase e, cursor := fun c => if c = e.cls then some e.peer else q.cursor c,
   sinceBulk := if e.cls = .bulk then 0 else min (q.sinceBulk + 1) (2^32 - 1),
   sinceProposal := if e.cls = .proposal then 0 else min (q.sinceProposal + 1) (2^32 - 1)}

/-- Ingress::pop. The u32 fairness counters use saturating addition both
when choosing a class and when advancing after a successful pop. -/
def pop [DecidableEq P] (q : Queue P) (every : Nat) : Option (Entry P × Queue P) :=
  match q.rows with
  | [] => none
  | a :: rest =>
    let e := next (rank q every) a rest
    some (e, afterPop q e)

/-- A pop fails exactly when ingress is empty. There is no arithmetic premise:
the saturating counters cannot stop a pop. -/
theorem pop_eq_none_iff [DecidableEq P] (q : Queue P) (every : Nat) :
    pop q every = none ↔ q.rows = [] := by
  cases rows : q.rows <;> simp [pop, rows]

/-- Every non-empty ingress serves a message, whatever the counters. -/
theorem pop_some [DecidableEq P] (q : Queue P) (every : Nat) (ready : q.rows ≠ []) :
    ∃ e after, pop q every = some (e, after) := by
  cases served : pop q every with
  | none => exact absurd ((pop_eq_none_iff q every).mp served) ready
  | some r => exact ⟨r.1, r.2, rfl⟩

/-- The counter after a pop: 0 when bulk was served, otherwise the u32
`since_bulk.saturating_add(1)`. -/
theorem pop_sinceBulk [DecidableEq P] {q : Queue P} {every : Nat} {e : Entry P} {after : Queue P}
    (served : pop q every = some (e, after)) :
    after.sinceBulk = if e.cls = .bulk then 0 else min (q.sinceBulk + 1) (2^32 - 1) := by
  cases rows : q.rows with
  | nil => simp [pop, rows] at served
  | cons a rest =>
    simp only [pop, rows, Option.some.injEq, Prod.mk.injEq] at served
    obtain ⟨rfl, rfl⟩ := served
    rfl

/-- The counter is always a u32 value after a pop, from any state. So a
counter that starts as a u32 value stays one and the `Nat` field is
faithful to the Rust `since_bulk: u32`. -/
theorem pop_sinceBulk_lt [DecidableEq P] {q : Queue P} {every : Nat} {e : Entry P} {after : Queue P}
    (served : pop q every = some (e, after)) : after.sinceBulk < 2^32 := by
  rw [pop_sinceBulk served]
  split
  · decide
  · exact Nat.lt_of_le_of_lt (Nat.min_le_right _ _) (by decide)

/-- A proposal or manifest resets its own counter. All other successful
pops advance it, including a reserved bulk turn. -/
theorem pop_sinceProposal [DecidableEq P] {q : Queue P} {every : Nat} {e : Entry P} {after : Queue P}
    (served : pop q every = some (e, after)) :
    after.sinceProposal = if e.cls = .proposal then 0 else min (q.sinceProposal + 1) (2^32 - 1) := by
  cases rows : q.rows with
  | nil => simp [pop, rows] at served
  | cons a rest =>
    simp only [pop, rows, Option.some.injEq, Prod.mk.injEq] at served
    obtain ⟨rfl, rfl⟩ := served
    rfl

theorem pop_sinceProposal_lt [DecidableEq P] {q : Queue P} {every : Nat} {e : Entry P} {after : Queue P}
    (served : pop q every = some (e, after)) : after.sinceProposal < 2^32 := by
  rw [pop_sinceProposal served]
  split
  · decide
  · exact Nat.lt_of_le_of_lt (Nat.min_le_right _ _) (by decide)

/-- For every u32 `bulk_every`, the saturating bulk-turn test agrees with the
unbounded comparison `since_bulk + 1 ≥ max bulk_every 1`. -/
theorem saturated_turn (s : Nat) {every : Nat} (fits : every < 2^32) :
    min (s + 1) (2^32 - 1) ≥ max every 1 ↔ s + 1 ≥ max every 1 := by
  omega

/-- Strict priority in this pop: lane order, then the successor of the cursor
among ready peers, with wraparound. Rows of one peer in one lane tie. -/
def precedes (q : Queue P) (every : Nat) (a b : Entry P) := less (rank q every a) (rank q every b)

private theorem keepFront (f : Entry P → Nat × Nat × Nat) (e : Entry P) (xs : List (Entry P))
    (best : ∀ x ∈ xs, less (f x) (f e) = false) : next f e xs = e := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    change next f (if less (f x) (f e) then x else e) xs = e
    rw [if_neg (by simp [best x (by simp)])]
    exact ih (fun v h => best v (List.mem_cons_of_mem x h))

/-- A Rust lane's selected peer contributes its front row. Any strictly
lower-priority prefix is skipped and later rows with equal rank stay queued. -/
theorem popFront [DecidableEq P] (q : Queue P) (every : Nat) (e : Entry P)
    (before after : List (Entry P)) (rows : q.rows = before ++ e :: after)
    (earlier : ∀ x ∈ before, precedes q every e x = true)
    (later : ∀ x ∈ after, precedes q every x e = false) :
    (pop q every).map Prod.fst = some e := by
  cases before with
  | nil =>
    simpa [pop, rows] using congrArg some (keepFront (rank q every) e after later)
  | cons a xs =>
    let f := rank q every
    have take : less (f e) (f (next f a xs)) = true := earlier _ (next_mem f a xs)
    have win : next f a (xs ++ e :: after) = e := by
      change List.foldl _ a (xs ++ e :: after) = e
      rw [List.foldl_append]
      change next f (if less (f e) (f (next f a xs)) then e else next f a xs) after = e
      rw [if_pos take]
      exact keepFront f e after later
    simpa [pop, rows, f] using congrArg some win

private theorem lessTrans {a b c : Nat × Nat × Nat}
    (ab : less a b = true) (bc : less b c = true) : less a c = true := by
  simp [less] at *
  omega

private structure FirstMinimum (f : Entry P → Nat × Nat × Nat) (rows : List (Entry P)) (e : Entry P) : Prop where
  minimal : ∀ x ∈ rows, less (f x) (f e) = false
  first : ∃ pre post, rows = pre ++ e :: post ∧ ∀ x ∈ pre, f x ≠ f e

private theorem scanFirst (f : Entry P → Nat × Nat × Nat) (rest done : List (Entry P)) (a : Entry P)
    (best : FirstMinimum f done a) : FirstMinimum f (done ++ rest) (next f a rest) := by
  induction rest generalizing a done with
  | nil => simpa [next] using best
  | cons x xs ih =>
    change FirstMinimum f (done ++ x :: xs) (next f (if less (f x) (f a) then x else a) xs)
    rw [show done ++ x :: xs = (done ++ [x]) ++ xs by simp]
    cases better : less (f x) (f a)
    · simp only [Bool.false_eq_true,if_false]
      apply ih
      refine ⟨?_,?_⟩
      · intro y hy
        rcases List.mem_append.mp hy with prior | last
        · exact best.minimal y prior
        · simpa [List.mem_singleton.mp last] using better
      · obtain ⟨pre,post,cut,first⟩ := best.first
        exact ⟨pre,post ++ [x],by simp [cut],first⟩
    · simp only [if_true]
      apply ih
      refine ⟨?_,done,[],rfl,?_⟩
      · intro y hy
        rcases List.mem_append.mp hy with prior | last
        · cases before : less (f y) (f x) with
          | false => rfl
          | true => have contra := (best.minimal y prior).symm.trans (lessTrans before better); contradiction
        · simp [List.mem_singleton.mp last,less]
      · intro y prior tied
        have no := best.minimal y prior
        rw [tied,better] at no
        contradiction

/-- Rows of one traffic class from one peer share the same rank at each
pop, regardless of their payload or the current cursor. -/
def fromLane (cls : Class) (peer : Nat) (e : Entry P) : Bool := e.cls == cls && e.peer == peer

private theorem popProjection [DecidableEq P] (q : Queue P) (every : Nat) (cls : Class) (peer : Nat)
    (a : Entry P) (rest : List (Entry P)) (rows : q.rows = a :: rest) :
    let e := next (rank q every) a rest
    (e :: q.rows.erase e).filter (fromLane cls peer) = q.rows.filter (fromLane cls peer) := by
  let f := rank q every
  let e := next f a rest
  change (e :: q.rows.erase e).filter _ = _
  have start : FirstMinimum f [a] a := by refine ⟨?_,[],[],rfl,by simp⟩; simp [less]
  obtain ⟨pre,post,cut,first⟩ := (scanFirst f rest [a] a start).first
  have cut' : q.rows = pre ++ e :: post := rows.trans cut
  have missing : e ∉ pre := fun he => first e he rfl
  rw [cut',List.erase_append_right _ missing,List.erase_cons_head]
  cases lane : fromLane cls peer e with
  | false => simp [lane]
  | true =>
    have empty : pre.filter (fromLane cls peer) = [] := by
      apply List.filter_eq_nil_iff.mpr
      intro x hx hit
      obtain ⟨xc,xp⟩ := (show x.cls = cls ∧ x.peer = peer by simpa [fromLane] using hit)
      obtain ⟨ec,ep⟩ := (show e.cls = cls ∧ e.peer = peer by simpa [fromLane] using lane)
      exact first x hx (by change rank q every x = rank q every e; simp [rank,xc,xp,ec,ep])
    simp [empty,lane]

private theorem firstClassServed [DecidableEq P] {q : Queue P} {every : Nat}
    {e : Entry P} {after : Queue P} {c : Class} (waiting : ∃ x ∈ q.rows, x.cls = c)
    (served : pop q every = some (e, after))
    (first : ∀ y : Entry P, (rank q every y).1 = 0 ↔ y.cls = c) : e.cls = c := by
  obtain ⟨x, member, cls⟩ := waiting
  cases rows : q.rows with
  | nil => simp [rows] at member
  | cons a rest =>
    have chosen : e = next (rank q every) a rest := by
      simp only [pop, rows, Option.some.injEq, Prod.mk.injEq] at served
      exact served.1.symm
    have start : FirstMinimum (rank q every) [a] a := by refine ⟨?_,[],[],rfl,by simp⟩; simp [less]
    have least := (scanFirst (rank q every) rest [a] a start).minimal x (by simpa [rows] using member)
    rw [← chosen] at least
    apply (first e).mp
    have low := (first x).mpr cls
    simp [less, low] at least
    omega

/-- O8 at the counter's bound. When the bulk-turn test is due, a pop with a
queued bulk row serves bulk and resets the counter. A saturated counter
`2^32 - 1` makes the test due for every u32 `bulk_every` (`saturated_due`), so
saturation never delays bulk. -/
theorem bulkServed [DecidableEq P] {q : Queue P} {every : Nat} {e : Entry P} {after : Queue P}
    (due : min (q.sinceBulk + 1) (2^32 - 1) ≥ max every 1) (waiting : ∃ x ∈ q.rows, x.cls = .bulk)
    (served : pop q every = some (e, after)) : e.cls = .bulk ∧ after.sinceBulk = 0 := by
  have turn : bulkTurn q every = true := by
    obtain ⟨x, member, bulk⟩ := waiting
    exact Bool.and_eq_true_iff.mpr ⟨decide_eq_true due, List.any_eq_true.mpr ⟨x, member, by simp [bulk]⟩⟩
  have isBulk := firstClassServed waiting served (by
    intro y
    show (classOrder _ _).idxOf y.cls = 0 ↔ y.cls = .bulk
    rw [turn]
    change [Class.bulk, .control, .proposal].idxOf y.cls = 0 ↔ y.cls = .bulk
    cases y.cls <;> decide)
  exact ⟨isBulk, by rw [pop_sinceBulk served, if_pos isBulk]⟩

/-- After eight other pops only a due bulk turn may delay a queued proposal. -/
private theorem proposalServed [DecidableEq P] {q : Queue P} {every : Nat}
    {e : Entry P} {after : Queue P} (due : 8 ≤ q.sinceProposal)
    (waiting : ∃ x ∈ q.rows, x.cls = .proposal) (free : bulkTurn q every = false)
    (served : pop q every = some (e, after)) : e.cls = .proposal := by
  have turn : proposalTurn q = true := by
    obtain ⟨x, member, proposal⟩ := waiting
    exact Bool.and_eq_true_iff.mpr ⟨decide_eq_true (by unfold proposalEvery; omega),
      List.any_eq_true.mpr ⟨x, member, by simp [proposal]⟩⟩
  apply firstClassServed waiting served
  intro y
  show (classOrder _ _).idxOf y.cls = 0 ↔ y.cls = .proposal
  rw [free, turn]
  cases y.cls <;> decide

/-- Consecutive successful pops missing a waiting proposal. Rows may change
arbitrarily between pops to model fresh arrivals, including a control storm.
Clearing the instance ends the run because it resets both counters. -/
def proposalSkipped [DecidableEq P] (every : Nat) : Nat → Queue P → Prop
  | 0, _ => True
  | n+1, q => (∃ x ∈ q.rows, x.cls = .proposal) ∧
    ∃ e after, ∃ rows : List (Entry P), pop q every = some (e, after) ∧ e.cls ≠ .proposal ∧
      proposalSkipped every n {after with rows := rows}

/-- With at least one non-bulk slot per period a continuously waiting
proposal class is served by the tenth pop. Bulk wins a collision on pop
nine, but then cannot be due again on the next pop. -/
theorem proposalBound [DecidableEq P] {every n : Nat} {q : Queue P} (share : 2 ≤ every)
    (skipped : proposalSkipped every n q) : n ≤ 9 := by
  suffices bound : n ≤ 8 - q.sinceProposal + 1 ∧ (8 ≤ q.sinceProposal → q.sinceBulk = 0 → n = 0) by
    omega
  induction n generalizing q with
  | zero => simp
  | succ n ih =>
    obtain ⟨waiting, e, after, rows, served, missed, tail⟩ := skipped
    have ⟨remaining, urgent⟩ := ih tail
    have inc := pop_sinceProposal served
    rw [if_neg missed] at inc
    change n ≤ 8 - after.sinceProposal + 1 at remaining
    change 8 ≤ after.sinceProposal → after.sinceBulk = 0 → n = 0 at urgent
    by_cases due : 8 ≤ q.sinceProposal
    · cases turn : bulkTurn q every with
      | false => exact absurd (proposalServed due waiting turn served) missed
      | true =>
        simp only [bulkTurn, Bool.and_eq_true, decide_eq_true_eq, List.any_eq_true, beq_iff_eq] at turn
        have reset := (bulkServed turn.1 turn.2 served).2
        have last := urgent (by omega) reset
        omega
    · omega

/-- A saturated counter makes the bulk-turn test due for every u32 `bulk_every`. -/
theorem saturated_due {q : Queue P} {every : Nat} (saturated : q.sinceBulk = 2^32 - 1)
    (fits : every < 2^32) : min (q.sinceBulk + 1) (2^32 - 1) ≥ max every 1 := by
  rw [saturated]
  omega

/-- Every call here services ingress. Ticks and local events consume separate
turns. A finite burst is allowed to drain without new arrivals or clear(). -/
def drain [DecidableEq P] (every : Nat) (q : Queue P) : Nat → List (Entry P)
  | 0 => []
  | n+1 => match pop q every with
    | none => []
    | some (e,rest) => e :: drain every rest n

theorem drain_perm [DecidableEq P] (q : Queue P) (every n : Nat) (size : q.rows.length = n) :
    (drain every q n).Perm q.rows := by
  induction n generalizing q with
  | zero => simp [drain, List.length_eq_zero_iff.mp size]
  | succ n ih =>
    cases rows : q.rows with
    | nil => simp [rows] at size
    | cons a rest =>
      let e := next (rank q every) a rest
      have mem : e ∈ q.rows := rows ▸ next_mem _ _ _
      let after := afterPop q e
      have step : pop q every = some (e,after) := by simp [pop,rows,e,after]
      have remaining : after.rows.length = n := by
        simp [after,afterPop,List.length_erase_of_mem mem,size]
      simpa [drain,step,rows] using (List.Perm.cons e (ih after remaining)).trans (List.perm_cons_erase mem).symm

/-- Each peer's messages in one lane emerge in exactly their original order
and multiplicity, even if other lanes and peers run between them. -/
theorem drainFIFO [DecidableEq P] (q : Queue P) (every n : Nat) (cls : Class) (peer : Nat)
    (size : q.rows.length = n) :
    (drain every q n).filter (fromLane cls peer) = q.rows.filter (fromLane cls peer) := by
  induction n generalizing q with
  | zero => simp [drain,List.length_eq_zero_iff.mp size]
  | succ n ih =>
    cases rows : q.rows with
    | nil => simp [rows] at size
    | cons a rest =>
      let e := next (rank q every) a rest
      let after := afterPop q e
      have step : pop q every = some (e,after) := by simp [pop,rows,e,after]
      have mem : e ∈ q.rows := rows ▸ next_mem _ a rest
      have remaining : after.rows.length = n := by simp [after,afterPop,List.length_erase_of_mem mem,size]
      have front := popProjection q every cls peer a rest rows
      have tail := ih after remaining
      cases inLane : fromLane cls peer e <;>
        simpa only [drain,step,rows,List.filter_cons,inLane,Bool.false_eq_true,if_false,if_true,tail]
          using (show (e :: after.rows).filter (fromLane cls peer) = _ from front)

theorem served [DecidableEq P] {decode : List UInt8 → Option P} {instanceOf outer a peer bytes q q'}
    (h : admitFrame decode instanceOf outer a peer bytes q = some q') (every : Nat) :
    ∃ v, decode bytes = some v ∧ instanceOf v = a.instanceId ∧ peer ∉ a.own ∧
      Envelope peer v ∈ drain every q' q'.rows.length := by
  obtain ⟨_,v,decoded,_,_,same,away,_,_,_,rfl⟩ := admission_iff.mp h
  refine ⟨v,decoded,same,away,(drain_perm _ every _ rfl).mem_iff.mpr ?_⟩
  simp [pushVote]

/-- Kernel::next_input gives a due tick and the local FIFO precedence before
asking ingress for a message. Only a serviced ingress turn consumes its head. -/
def nextInput [DecidableEq P] (core : DriverTick.Core) (now : DriverTick.Millis)
    (localEvents : List Nat) (every : Nat) (q : Queue P) : Option (Entry P × Queue P) :=
  if DriverTick.coreWakeup core ≤ now.val || !localEvents.isEmpty then none else pop q every

theorem selectedInput [DecidableEq P] {core now locals every q} {e : Entry P} {after} :
    nextInput core now locals every q = some (e,after) ↔
      now.val < DriverTick.coreWakeup core ∧ locals = [] ∧ pop q every = some (e,after) := by
  cases locals <;> simp [nextInput, Nat.not_le]

inductive HeightRoute where | drop | statusReply | current
  deriving DecidableEq

structure Round where
  halted : Bool
  instanceId : Nat
  tip : UInt64
  height : UInt64
  awaiting : Bool
  members : List Nat

/-- The current-height branch precedes the next-height test, including at
u64::MAX. Only next and committed height replies consult the forwarding peer. -/
def atHeight (s : Round) (peer instanceId : Nat) (height : UInt64) : HeightRoute :=
  if s.halted || instanceId != s.instanceId then .drop
  else if height ≤ s.tip then status
  else if height == s.height && !s.awaiting then .current
  else if height.toNat == min (2^64-1) (s.height.toNat+1) then status else .drop
where
  status := if s.members.contains peer then .statusReply else .drop

theorem current_iff (s : Round) (peer i : Nat) (h : UInt64) :
    atHeight s peer i h = .current ↔ s.halted = false ∧ i = s.instanceId ∧ s.tip < h ∧
      h = s.height ∧ s.awaiting = false := by
  simp only [atHeight, atHeight.status]
  grind

private def sample : Queue Nat :=
  {rows := [⟨3,.control,.status 0⟩, Envelope 3 2, Envelope 1 4,
            ⟨9,.bulk,.other 1⟩, ⟨5,.proposal,.other 3⟩], cursor := fun _ => some 1, sinceBulk := 2}

/-- Incoming peer 3 evicts only its own oldest non-Status. The due bulk
turn goes first, followed by peer 3, wrap to 1, and the newly queued vote. -/
example : drain 3 (pushVote sample 2 3 5) 5 =
    [⟨9,.bulk,.other 1⟩,⟨3,.control,.status 0⟩,Envelope 1 4,Envelope 3 5,⟨5,.proposal,.other 3⟩] := by
  decide +kernel
/-- With both counters saturated, the bulk pop preserves the pending
proposal turn ahead of all three control messages. -/
example : drain 10 {sample with sinceBulk := 2^32 - 1, sinceProposal := 2^32 - 1} 2 =
    [⟨9,.bulk,.other 1⟩, ⟨5,.proposal,.other 3⟩] := by decide +kernel
example : (pushVote ({rows := [⟨3,.control,.status 9⟩]} : Queue Nat) 0 3 12).rows =
    [⟨3,.control,.status 9⟩, Envelope 3 12] := by decide +kernel
example : atHeight ⟨false,7,2^64-2,2^64-1,false,[]⟩ 8 7 (2^64-1) = .current := by decide +kernel

private def lanes (bulk proposal : Bool) :=
  "[" ++ String.intercalate "," ((classOrder bulk proposal).map fun c => toString c.id) ++ "]"

def rustRules : List (String × String) := [
  ("receiveKernel", "pub fn receive(&mut self, from: PublicKey, msg: WireMessage, class: TrafficClass) {
     admit_message(&self.ingress, &self.own, &self.instance, from, msg, class); }"),
  ("admitPeer", "pub fn admit_message(ingress: &Mutex<Ingress>, own: &[PublicKey], instance: &Hash32,
     from: PublicKey, msg: WireMessage, class: TrafficClass,) -> bool {
     if own.contains(&from) || msg.instance() != instance { return false; }
     ingress.lock().push(from, msg, class); true }"),
  ("deliverWire", "pub fn deliver(&self, from: &PublicKey, frame: &[u8]) -> bool {
     if self.shared.node_gate.is_closed() { return false; }
     WireMessage::decode(frame, self.shared.frame_limit).is_ok_and(|msg| self.deliver_message(from.clone(), msg)) }"),
  ("ingressClass", "pub fn lane(class: TrafficClass) -> usize { match class {
    TrafficClass::Control => 0, TrafficClass::Proposal => 1, TrafficClass::Bulk => 2, } }"),
  ("ingressPop", "pub fn pop(&mut self) -> Option<(PublicKey, WireMessage)> {
    let bulk_turn = self.since_bulk.saturating_add(1) >= self.limits.bulk_every.max(1) && self.lanes[2].len > 0;
    let proposal_turn = self.since_proposal.saturating_add(1) >= " ++ toString proposalEvery ++ "
      && self.lanes[1].len > 0 && !cfg!(all(test, sumeragi_core_mutation = \"HC1113\"));
    let order: [usize; 3] = if bulk_turn { " ++ lanes true false ++ " } else if proposal_turn {
      " ++ lanes false true ++ " } else { " ++ lanes false false ++ " };
    for lane in order { if let Some(next) = self.lanes[lane].pop() {
      self.since_proposal = if lane == 1 { 0 } else { self.since_proposal.saturating_add(1) };
      self.since_bulk = if lane == 2 { 0 } else { self.since_bulk.saturating_add(1) }; return Some(next); } } None }"),
  ("lanePush", "fn push(&mut self, from: PublicKey, msg: WireMessage, cap: usize) -> bool {
    let queue = self.peers.entry(from).or_default(); if is_status(&msg)
    && let Some(slot) = queue.iter_mut().find(|m| is_status(m)) { *slot = msg; return false; }
    let dropped = if queue.len() >= cap.max(1) && let Some(oldest) = queue.iter().position(|m| !is_status(m)) {
      queue.remove(oldest); self.len -= 1; true } else { false };
    queue.push_back(msg); self.len += 1; dropped }"),
  ("lanePop", "fn pop(&mut self) -> Option<(PublicKey, WireMessage)> {
    if self.len == 0 { return None; } let after = match &self.cursor { Some(last) =>
      self.peers.range::<PublicKey,_>((Bound::Excluded(last),Bound::Unbounded)).next(), None => None, };
    let peer = after.or_else(|| self.peers.iter().next()).map(|(k,_)| k.clone())?;
    let queue = self.peers.get_mut(&peer)?; let msg = queue.pop_front()?;
    if queue.is_empty() { self.peers.remove(&peer); } self.len -= 1; self.cursor = Some(peer.clone());
    Some((peer,msg)) }"),
  ("dispatchMessage", "Event::Message { from, msg } => self.on_message(&from, msg),"),
  ("intakeGuard", "if msg.instance() != &self.instance || msg.check_limits().is_err()
    || !msg.owned_bytes_admitted_to(&self.body_budget) { return; }"),
  ("roundHeight", "let Some(height) = msg.round_height() else { return; };
    if height <= self.tip.height { return self.on_committed_height(from, &msg); }
    if height == self.height && !self.awaiting { return self.on_current(from,msg); }
    if height == self.height.saturating_add(1) { return self.on_next_height(from,msg); }"),
  ("receiveOuterGuard","if shared.node_gate.is_closed() || !shared.alive.load(Ordering::Acquire)
    || msg.instance() != &shared.instance || shared.own.contains(&from) { return false; }"),
  ("receiveLockedGuard","let Some(mut pending) = shared.pending_admission.try_lock() else { return false; };
    if shared.node_gate.is_closed() || !shared.alive.load(Ordering::Acquire) { return false; }"),
  ("receiveEnqueue","let class = msg.traffic_class(); let queued = admit_message(&shared.ingress,
    &shared.own, &shared.instance, from, msg, class,);"),
  ("receiveVoteHeight","Self::Vote(x) => Some(x.height),"),
  ("receiveVoteLimits","Self::Vote(_) | Self::SyncRequest(_) | Self::PayloadRequest(_) => Ok(()),")]

end Sumeragi.VoteIngress
