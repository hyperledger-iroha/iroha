import Sumeragi.ViewDeadline

/-! Core deadlines, the node's O5 selection, and dispatch to the view-timeout
branch. The local queue holds arbitrary events (including an explicitly queued
Tick). Here the result identifies the *source* of an event. The ingress list
represents the pop order that the ingress scheduler supplies. -/
namespace Sumeragi.DriverTick

abbrev Millis := ViewDeadline.Word
abbrev maxMillis := ViewDeadline.maxMillis

inductive Slot where
  | build | stage1 | stage2 | retx0 | retx1 | view | rebroadcast | status | probe | sync | fetch | exec
  deriving DecidableEq, Repr

def slots : List Slot :=
  [.build, .stage1, .stage2, .retx0, .retx1, .view, .rebroadcast, .status, .probe, .sync, .fetch, .exec]

private theorem allSlots (k : Slot) : k ∈ slots := by cases k <;> simp [slots]

def Slot.rust : Slot → String × String
  | .build => ("build", "self.build_deadline()")
  | .stage1 => ("stage1", "self.stage1_deadline()")
  | .stage2 => ("stage2", "self.stage2_deadline()")
  | .retx0 => ("retx0", "self.retx[0].map(|r| r.next)")
  | .retx1 => ("retx1", "self.retx[1].map(|r| r.next)")
  | .view => ("view", "self.view_deadline()")
  | .rebroadcast => ("rebroadcast", "Some(self.last_rebroadcast.saturating_add(self.local.rebroadcast_interval),)")
  | .status => ("status", "Some(self.status_deadline())")
  | .probe => ("probe", "self.probe_deadline()")
  | .sync => ("sync", "self.sync.deadline()")
  | .fetch => ("fetch", "self.wants.values().map(|want| want.next_retry).min()")
  | .exec => ("exec", "self.exec.values().filter_map(|state| match state {
      ExecState::RetryAt { at, .. } => Some(*at), _ => None, }).min()")

private def tableRow (slot : Slot) : String :=
  let (key, term) := slot.rust
  let trailing := match slot with
    | .rebroadcast | .fetch | .exec => ","
    | _ => ""
  "(\"" ++ key ++ "\", " ++ term ++ trailing ++ ")"

def deadlineTableRust := "pub(super) fn deadlines(&self) -> [(&'static str, Option<Millis>); 12] {
  [" ++ String.intercalate "," (slots.map tableRow) ++ ",] }"

/-- Input to the minimum after computing the twelve per-subsystem deadlines.
The view-deadline calculation itself is verified in ViewDeadline. -/
structure Core where
  halted : Bool
  atSlot : Slot → Option Millis

private def earliest (atSlot : Slot → Option Millis) : List Slot → Nat
  | [] => maxMillis
  | k :: ks => min ((atSlot k).map Fin.val |>.getD maxMillis) (earliest atSlot ks)

def coreWakeup (s : Core) : Nat :=
  if s.halted then maxMillis else earliest s.atSlot slots

def coreWakeupRust := "pub fn next_wakeup(&self) -> Millis {
  if self.halted.is_some() { return Millis::MAX; }
  self.deadlines().into_iter().filter_map(|(_, deadline)| deadline).min().unwrap_or(Millis::MAX) }"

private theorem earliest_le (d : Slot → Option Millis) (ks : List Slot) (n : Nat) :
    earliest d ks ≤ n ↔ maxMillis ≤ n ∨ ∃ k ∈ ks, ∃ t, d k = some t ∧ t.val ≤ n := by
  induction ks with
  | nil => simp [earliest]
  | cons k ks ih =>
    have minLe (a b : Nat) : min a b ≤ n ↔ a ≤ n ∨ b ≤ n := by omega
    cases eq : d k <;>
      simp [earliest, eq, minLe, ih, List.mem_cons] <;> grind

/-- The MAX fallback also compares due at exactly u64::MAX, including when
the Core has halted. Core::handle separately guards entry to on_tick. -/
theorem due_iff (s : Core) (now : Millis) :
    coreWakeup s ≤ now.val ↔ now.val = maxMillis ∨
      (s.halted = false ∧ ∃ k t, s.atSlot k = some t ∧ t.val ≤ now.val) := by
  have bound : now.val ≤ maxMillis := by have := now.isLt; unfold maxMillis ViewDeadline.maxMillis; omega
  have edge : maxMillis ≤ now.val ↔ now.val = maxMillis := by omega
  cases h : s.halted <;> simp [coreWakeup, h, earliest_le, allSlots, edge]

structure Queues where
  localEvents : List Nat
  ingress : List Nat
  deriving DecidableEq, Repr

inductive Source where | timer | localEvent (id : Nat) | message (id : Nat)
  deriving DecidableEq, Repr

private inductive Priority where | timer | localEvent | message
private def order : List Priority := [.timer, .localEvent, .message]

private def Priority.poll (now : Millis) (s : Core) (q : Queues) :
    Priority → Option (Source × Queues)
  | .timer => if coreWakeup s ≤ now.val then some (.timer, q) else none
  | .localEvent => q.localEvents.head?.map (fun id => (.localEvent id, {q with localEvents := q.localEvents.tail}))
  | .message => q.ingress.head?.map (fun id => (.message id, {q with ingress := q.ingress.tail}))

private def Priority.rust : Priority → String
  | .timer => "if self.core.next_wakeup() <= now { return Some(Event::Tick); }"
  | .localEvent => "if let Some(event) = self.local.pop_front() { return Some(event); }"
  | .message => "let (from, msg) = self.ingress.lock().pop()?; Some(Event::Message { from, msg })"

def nextInput (s : Core) (q : Queues) (now : Millis) : Option (Source × Queues) :=
  order.findSome? (Priority.poll now s q)

def nextInputRust := "pub fn next_input(&mut self, now: Millis) -> Option<Event> {
  self.now = now; " ++ String.intercalate " " (order.map Priority.rust) ++ " }"

def dispatchTickRust := "Event::Tick => self.on_tick(),"

/-- The loop's requested park duration includes worker deadlines which do not
by themselves trigger a Core Tick. The clock argument is the wait-time sample. -/
structure Wakeups where
  persist : Millis
  exec : Millis
  serve : Millis
  pendingMessage : Millis

private inductive Operand where | core | persist | exec | serve | kernel | message | now | cap
private inductive Expr where
  | load (value : Operand)
  | minimum (a b : Expr)
  | satSub (a b : Expr)

private def Expr.eval (read : Operand → Nat) : Expr → Nat
  | .load value => read value
  | .minimum a b => min (a.eval read) (b.eval read)
  | .satSub a b => a.eval read - b.eval read

private def Expr.rust (read : Operand → String) : Expr → String
  | .load value => read value
  | .minimum a b => a.rust read ++ ".min(" ++ b.rust read ++ ")"
  | .satSub a b => a.rust read ++ ".saturating_sub(" ++ b.rust read ++ ")"

private def kernelExpr := Expr.minimum (.minimum (.minimum (.load .core) (.load .persist))
  (.load .exec)) (.load .serve)
private def parkExpr := Expr.minimum (.satSub (.minimum (.load .kernel) (.load .message)) (.load .now)) (.load .cap)

private def rustOperand : Operand → String
  | .core => "self.core.next_wakeup()"
  | .persist => "self.persist.wakeup()"
  | .exec => "self.exec.wakeup()"
  | .serve => "self.serve.wakeup()"
  | .kernel => "kernel.next_wakeup()"
  | .message => "shared.pending_message_wakeup()"
  | .now => "clock.now()"
  | .cap => "MAX_IDLE_WAIT_MS"

private def values (s : Core) (w : Wakeups) (now cap : Millis) (kernel : Nat) : Operand → Nat
  | .core => coreWakeup s
  | .persist => w.persist.val
  | .exec => w.exec.val
  | .serve => w.serve.val
  | .kernel => kernel
  | .message => w.pendingMessage.val
  | .now => now.val
  | .cap => cap.val

def parkTime (s : Core) (w : Wakeups) (now cap : Millis) : Nat :=
  let kernel := kernelExpr.eval (values s w now cap 0)
  parkExpr.eval (values s w now cap kernel)

def kernelWakeRust := "pub fn next_wakeup(&self) -> Millis { " ++ kernelExpr.rust rustOperand ++ " }"
def parkTimeRust := "let wait = " ++ parkExpr.rust rustOperand ++ ";"

theorem parkBound (s : Core) (w : Wakeups) (now cap : Millis) :
    parkTime s w now cap ≤ coreWakeup s - now.val ∧ parkTime s w now cap ≤ cap.val := by
  simp only [parkTime, parkExpr, kernelExpr, Expr.eval, values]
  omega

theorem dueNeverParks (s : Core) (w : Wakeups) (now cap : Millis) (due : coreWakeup s ≤ now.val) :
    parkTime s w now cap = 0 := by have := (parkBound s w now cap).1; omega

def rustRules : List (String × String) :=
  [("coreWakeup", coreWakeupRust), ("deadlineTable", deadlineTableRust), ("nextInput", nextInputRust),
   ("kernelWake", kernelWakeRust), ("idleWait", parkTimeRust)]

/-- A due deadline picks the timer and leaves both queues intact. A synthetic
tick cannot be selected early, regardless of what local events contain. -/
theorem selectsTimer (s : Core) (q : Queues) (now : Millis) :
    nextInput s q now = some (.timer, q) ↔ coreWakeup s ≤ now.val := by
  rcases q with ⟨l, m⟩
  cases l <;> cases m <;> simp [nextInput, order, Priority.poll, List.findSome?] <;> split <;> simp_all

theorem selectsLocal (s : Core) (now : Millis) (early : now.val < coreWakeup s)
    (id : Nat) (rest ingress : List Nat) :
    nextInput s ⟨id :: rest, ingress⟩ now = some (.localEvent id, ⟨rest, ingress⟩) := by
  simp [nextInput, order, Priority.poll, List.findSome?, Nat.not_le_of_lt early]

theorem selectsIngress (s : Core) (now : Millis) (early : now.val < coreWakeup s)
    (id : Nat) (rest : List Nat) :
    nextInput s ⟨[], id :: rest⟩ now = some (.message id, ⟨[], rest⟩) := by
  simp [nextInput, order, Priority.poll, List.findSome?, Nat.not_le_of_lt early]

theorem selectsEmpty (s : Core) (now : Millis) (early : now.val < coreWakeup s) :
    nextInput s ⟨[],[]⟩ now = none := by
  simp [nextInput, order, Priority.poll, List.findSome?, Nat.not_le_of_lt early]

private theorem crossing (sample : Nat → Millis) (deadline epsilon n : Nat)
    (start : (sample 0).val ≤ deadline) (reached : deadline ≤ (sample n).val)
    (gaps : ∀ i < n, (sample (i+1)).val ≤ (sample i).val + epsilon) :
    ∃ i ≤ n, deadline ≤ (sample i).val ∧ (sample i).val ≤ deadline + epsilon ∧
      ∀ j < i, (sample j).val < deadline := by
  induction n using Nat.strongRecOn with
  | ind n ih =>
    by_cases earlier : ∃ j < n, deadline ≤ (sample j).val
    · obtain ⟨j, hj, due⟩ := earlier
      obtain ⟨i, hi, facts⟩ := ih j hj due (fun k hk => gaps k (by omega))
      exact ⟨i, by omega, facts⟩
    · have first (j : Nat) (hj : j < n) : (sample j).val < deadline :=
        Nat.lt_of_not_ge (fun due => earlier ⟨j, hj, due⟩)
      refine ⟨n, Nat.le_refl _, reached, ?_, first⟩
      cases n with
      | zero => omega
      | succ k => have := gaps k (by omega); have := first k (by omega); omega

/-- Samples are actual calls to next_input in run_loop after completion draining,
worker dispatch, and gate admission. If a deadline remains present and the loop
services this instance across it with gaps ≤ ε, arbitrary local/ingress backlogs
cannot add to ε. Clock progress, loop admission and service are hypotheses. -/
theorem tickWithin (states : Nat → Core) (queues : Nat → Queues) (sample : Nat → Millis)
    (slot : Slot) (deadline : Millis) (epsilon n : Nat)
    (start : (sample 0).val ≤ deadline.val) (reached : deadline.val ≤ (sample n).val)
    (gaps : ∀ i < n, (sample (i+1)).val ≤ (sample i).val + epsilon)
    (active : ∀ i ≤ n, (∀ j < i, (sample j).val < deadline.val) →
      (states i).halted = false ∧ (states i).atSlot slot = some deadline) :
    ∃ i ≤ n, deadline.val ≤ (sample i).val ∧ (sample i).val ≤ deadline.val + epsilon ∧
      nextInput (states i) (queues i) (sample i) = some (.timer, queues i) ∧
      (states i).halted = false ∧ (states i).atSlot slot = some deadline := by
  obtain ⟨i, hi, lo, up, first⟩ := crossing sample deadline.val epsilon n start reached gaps
  obtain ⟨live, pending⟩ := active i hi first
  exact ⟨i, hi, lo, up, (selectsTimer ..).mpr ((due_iff ..).mpr (.inr ⟨live, slot, deadline, pending, lo⟩)),
    live, pending⟩

def clockAtHandle (stored sample : Millis) : Millis :=
  ⟨max stored.val sample.val, by have := stored.isLt; have := sample.isLt; omega⟩

/-- At a successful loop dispatch, stable eligibility and timing across the
build/stage/retransmit handlers suffice for this tick to request the timeout.
The stored Core clock is max(old, sampled) at handle entry. -/
theorem dueViewRequestsTimeout (s : Core) (q : Queues) (sample stored : Millis)
    (live : s.halted = false) (r : ViewDeadline.Round) (last : Option Millis) (duration d : Millis)
    (viewSlot : s.atSlot .view = some d) (due : d.val ≤ sample.val)
    (stillDue : ViewDeadline.deadline r duration ≤ d.val)
    (fresh : ∀ old ∈ last, old.val < r.view.val) :
    nextInput s q sample = some (.timer, q) ∧
      ViewDeadline.request true last r duration (clockAtHandle stored sample) = some r.view := by
  have now : sample.val ≤ (clockAtHandle stored sample).val := Nat.le_max_right _ _
  exact ⟨(selectsTimer ..).mpr ((due_iff ..).mpr (.inr ⟨live, .view, d, viewSlot, due⟩)),
    (ViewDeadline.request_iff ..).mpr ⟨rfl, fresh, by omega, rfl⟩⟩

end Sumeragi.DriverTick
