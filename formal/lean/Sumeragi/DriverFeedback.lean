import Sumeragi.CertifiedApply
import Sumeragi.DriverTick

/-! The return path from ExecSched to Core::on_block_applied. The scheduler
drains its event vector in order. Publication recovery enters Core immediately,
even with older local events waiting. Frame-limit reports and metrics change
neither the event nor its place in the local queue.

A reached input turn describes the loop at the second node gate, following absorption,
the first poll and worker dispatch. Later arrivals include local outputs of the
previous handler and intervening completions in arrival order. An opaque item
denotes any other local event. Normal returns, the observed deadlines and the
effects of unrelated handlers are inputs. The observation ends at dispatch,
before Core checks the header or changes its configuration window.

After `Kernel::handle` returns the native loop checks this input's new outputs
for an SR46 contradiction. A contradiction halts Core (`handlerHalt`) and the
loop never reaches the next poll. Its trace ends here or the next turn has
`reached = false`. The worker delivery theorem requires `Live`, which excludes
such a halt and requires each turn to be reached. Durability of the refusal
and the next startup's key check are outside this theorem. -/
namespace Sumeragi.DriverFeedback

open CommitApply (Head appliedEvent)

inductive Item where
  | worker (event : CommitApply.Event)
  | other (id : Nat)
  deriving DecidableEq, Repr

structure Queue where
  halted : Bool
  pending : List Item
  deriving DecidableEq, Repr

def immediate : Item → Bool
  | .worker (.recovery _) => true
  | _ => false

def terminal : Item → Bool
  | .worker (.diverged ..) | .worker (.recovery _) => true
  | _ => false

/-- On synchronous recovery Core either was already halted or emits a halt.
Routing that halt adds no local answer to the drained scheduler. The Rust
outbox independently removes outstanding sends and execution operations. -/
def collect (q : Queue) : List Item → Queue
  | [] => q
  | e :: rest =>
    let next := if immediate e then {q with halted := true}
                else {q with pending := q.pending ++ [e]}
    collect next rest

theorem collected (q : Queue) (events : List Item) :
    collect q events =
      ⟨q.halted || events.any immediate, q.pending ++ events.filter (fun e => !immediate e)⟩ := by
  induction events generalizing q with
  | nil => simp [collect]
  | cons e es ih =>
    cases flag : immediate e <;> simp [collect,flag,ih,List.append_assoc]

structure Turn where
  /-- Drain finished, workers accepted the first dispatch and the node gate opened. -/
  reached : Bool := true
  incoming : List Item := []
  now : DriverTick.Millis
  deadlines : DriverTick.Slot → Option DriverTick.Millis := fun _ => none
  ingress : List Nat := []
  /-- A selected input can itself halt Core, including a rejected prior notice. -/
  handlerHalt : Bool := false

inductive Dispatch where
  | notice (event : CommitApply.Event)
  | timer
  | handled (item : Item)
  | message (id : Nat)
  | suppressed
  | idle
  deriving DecidableEq, Repr

private def dispatch (halted : Bool) (e : Item) : Dispatch :=
  if halted then .suppressed else match e with
  | .worker (.blockApplied h hash hdr cfg) => .notice (.blockApplied h hash hdr cfg)
  | other => .handled other

/-- Local identifiers are positions for this call to the existing O5 selector.
The object handed to Core is the actual queue head. Equal-valued occurrences
therefore remain distinct positions. Ingress can only win on an empty queue. -/
def select (q : Queue) (t : Turn) : Dispatch × Queue :=
  let core : DriverTick.Core := ⟨q.halted,t.deadlines⟩
  let queues : DriverTick.Queues := ⟨List.range q.pending.length,t.ingress⟩
  let next := {q with halted := q.halted || t.handlerHalt}
  match DriverTick.nextInput core queues t.now with
  | none => (.idle,q)
  | some (.timer,_) => (if q.halted then .suppressed else .timer,next)
  | some (.message id,_) => (.message id,next)
  | some (.localEvent _,_) =>
    match q.pending with
    | [] => (.idle,q)
    | e :: rest =>
      (dispatch q.halted e,⟨next.halted || terminal e,rest⟩)

/-- Body-store admission (`driver::custody::admit`, spec §7.4) runs on the selected
input before Core. It refuses only a body (`BodyAvailable` or `PayloadAuthored`), which
this model treats as an opaque item: a refused body is dropped as a late body would be,
and the core's want stays open. A scheduler item is always handed on unchanged, so every
theorem below about notices, recovery and their order holds with admission in place. -/
def admit (refuse : Nat → Bool) : Item → Option Item
  | .worker e => some (.worker e)
  | .other id => if refuse id then none else some (.other id)

/-- Admission is the identity on scheduler items. -/
theorem admitWorker (refuse : Nat → Bool) (e : CommitApply.Event) :
    admit refuse (.worker e) = some (.worker e) := rfl

/-- Admission refuses nothing but opaque items. -/
theorem admitRefusesOnlyOpaque (refuse : Nat → Bool) (item : Item) (refused : admit refuse item = none) :
    ∃ id, item = .other id ∧ refuse id = true := by
  cases item with
  | worker e => simp [admit] at refused
  | other id =>
    refine ⟨id, rfl, ?_⟩
    cases h : refuse id <;> simp [admit, h] at refused ⊢

/-- A failed gate or earlier loop exit cannot be followed by another
selection on this invocation. Events gathered before selection include the
synchronous recovery branch of collect. -/
def run (q : Queue) : List Turn → List Dispatch
  | [] => []
  | t :: rest =>
    if t.reached then
      let (observed,next) := select (collect q t.incoming) t
      observed :: run next rest
    else []

private theorem timer (q : Queue) (t : Turn)
    (due : DriverTick.coreWakeup ⟨q.halted,t.deadlines⟩ ≤ t.now.val) :
    select q t = (if q.halted then .suppressed else .timer,{q with halted := q.halted || t.handlerHalt}) := by
  simp [select,(DriverTick.selectsTimer _ _ _).mpr due]

private theorem selected (halted : Bool) (e : Item) (rest : List Item) (t : Turn)
    (early : t.now.val < DriverTick.coreWakeup ⟨halted,t.deadlines⟩) :
    select ⟨halted,e :: rest⟩ t =
      (dispatch halted e,⟨halted || t.handlerHalt || terminal e,rest⟩) := by
  simp [select,List.range_succ_eq_map,DriverTick.selectsLocal _ _ early]

/-- A handler entry always consumes this occurrence of a worker answer.
The output carries its exact height, hash, header and returned config. -/
theorem selectedOrigin {q : Queue} {t : Turn} {e : CommitApply.Event}
    (hit : (select q t).1 = .notice e) :
    q.halted = false ∧ q.pending = .worker e :: (select q t).2.pending := by
  cases q with
  | mk halted pending =>
    cases pending with
    | nil =>
      simp only [select,List.length_nil,List.range_zero] at hit
      split at hit <;> simp_all
      split at hit <;> contradiction
    | cons item rest =>
      by_cases due : DriverTick.coreWakeup ⟨halted,t.deadlines⟩ ≤ t.now.val
      · rw [timer _ _ due] at hit
        cases halted <;> contradiction
      rw [selected _ _ _ _ (Nat.lt_of_not_ge due)] at hit ⊢
      cases halted <;> cases item with
      | other => simp [dispatch] at hit
      | worker answer => cases answer <;> simp_all [dispatch]

private theorem pendingOrigin (q : Queue) (t : Turn) (item : Item)
    (waiting : item ∈ (select q t).2.pending) : item ∈ q.pending := by
  cases q with
  | mk stopped pending =>
    cases pending with
    | nil =>
      simp only [select,List.length_nil,List.range_zero] at waiting
      split at waiting <;> simp_all
    | cons e rest =>
      by_cases due : DriverTick.coreWakeup ⟨stopped,t.deadlines⟩ ≤ t.now.val
      · rw [timer _ _ due] at waiting
        exact waiting
      rw [selected _ _ _ _ (Nat.lt_of_not_ge due)] at waiting
      exact List.mem_cons_of_mem e waiting

theorem origin {q : Queue} {turns : List Turn} {e : CommitApply.Event}
    (hit : Dispatch.notice e ∈ run q turns) :
    Item.worker e ∈ q.pending ∨ ∃ t ∈ turns, Item.worker e ∈ t.incoming := by
  induction turns generalizing q with
  | nil => simp [run] at hit
  | cons t ts ih =>
    cases reached : t.reached with
    | false => simp [run,reached] at hit
    | true =>
      simp only [run,reached,↓reduceIte,List.mem_cons] at hit
      have prior : Item.worker e ∈ (collect q t.incoming).pending ∨
          ∃ u ∈ ts, Item.worker e ∈ u.incoming := by
        rcases hit with now | later
        · exact Or.inl (by rw [(selectedOrigin now.symm).2]; simp)
        rcases ih later with waiting | more
        · exact Or.inl (pendingOrigin _ _ _ waiting)
        · exact Or.inr more
      rw [collected] at prior
      simp only [List.mem_append,List.mem_filter] at prior
      rcases prior with (here | incoming) | ⟨u,mem,later⟩
      · exact Or.inl here
      · exact Or.inr ⟨t,List.mem_cons_self,incoming.1⟩
      · exact Or.inr ⟨u,List.mem_cons_of_mem _ mem,later⟩

theorem halted (q : Queue) (stopped : q.halted = true) (ts : List Turn) (e : CommitApply.Event) :
    Dispatch.notice e ∉ run q ts := by
  induction ts generalizing q with
  | nil => simp [run]
  | cons t ts ih =>
    have blocked : (collect q t.incoming).halted = true := by simp [collected,stopped]
    have no : (select (collect q t.incoming) t).1 ≠ .notice e := by
      intro hit
      exact Bool.false_ne_true ((selectedOrigin hit).1.symm.trans blocked)
    have stays : (select (collect q t.incoming) t).2.halted = true := by
      simp only [select,blocked,Bool.true_or,↓reduceIte]
      split <;> try rfl
      all_goals first | exact blocked | split <;> first | exact blocked | rfl
    cases gate : t.reached <;> simp [run,gate,Ne.symm no,ih _ stays]

/-- Recovery bypasses timer and queue ordering even if a previously collected
BlockApplied is about to be selected. Subsequent local pops go to serve_only. -/
theorem recoveryStops (q : Queue) (before after : List Item) (height : UInt64)
    (ts : List Turn) (e : CommitApply.Event) :
    Dispatch.notice e ∉ run (collect q (before ++ .worker (.recovery height) :: after)) ts := by
  apply halted
  simp [collected,immediate]

def Safe (prior : List Item) : Prop := ∀ e ∈ prior, terminal e = false

def Live (turns : List Turn) : Prop :=
  ∀ t ∈ turns, t.reached = true ∧ t.incoming.any immediate = false ∧ t.handlerHalt = false

/-- Number of selections available to a continuously nonempty local queue
while Core is live. This makes starvation by perpetually due timers explicit. -/
def opportunities : List Turn → Nat
  | [] => 0
  | t :: rest =>
    if DriverTick.coreWakeup ⟨false,t.deadlines⟩ ≤ t.now.val then opportunities rest
    else opportunities rest + 1

private theorem position (job : Head) (cfg : Nat) (ts : List Turn) (prior later : List Item)
    (safe : Safe prior) (live : Live ts) (capacity : prior.length < opportunities ts) :
    ∃ i, i < ts.length ∧ opportunities (ts.take i) = prior.length ∧
      (run ⟨false,prior ++ .worker (appliedEvent job cfg) :: later⟩ ts)[i]? =
        some (.notice (appliedEvent job cfg)) := by
  induction ts generalizing prior later with
  | nil => simp [opportunities] at capacity
  | cons t ts ih =>
    obtain ⟨gate,clear,normal⟩ := live t List.mem_cons_self
    have continues : Live ts := fun u mem => live u (List.mem_cons_of_mem _ mem)
    simp only [run,gate,↓reduceIte,collected,clear,Bool.or_false,List.append_assoc,List.cons_append]
    let suffix := later ++ t.incoming.filter (fun e => !immediate e)
    by_cases due : DriverTick.coreWakeup ⟨false,t.deadlines⟩ ≤ t.now.val
    · rw [opportunities,if_pos due] at capacity
      obtain ⟨i,bound,rank,hit⟩ := ih prior suffix safe continues capacity
      refine ⟨i+1,by simpa using bound,?_,?_⟩
      · simp [opportunities,due,rank]
      · rw [timer _ _ due]
        simpa [normal] using hit
    · rw [opportunities,if_neg due] at capacity
      cases prior with
      | nil =>
        refine ⟨0,by simp,by rfl,?_⟩
        rw [List.nil_append,selected _ _ _ _ (Nat.lt_of_not_ge due)]
        rfl
      | cons e es =>
        have nextSafe : Safe es := fun v mem => safe v (List.mem_cons_of_mem _ mem)
        have head := safe e List.mem_cons_self
        have enough : es.length < opportunities ts := by simp at capacity; omega
        obtain ⟨i,bound,rank,hit⟩ := ih es suffix nextSafe continues enough
        refine ⟨i+1,by simpa using bound,?_,?_⟩
        · simp [opportunities,due,rank]
        · rw [List.cons_append,selected _ _ _ _ (Nat.lt_of_not_ge due)]
          simpa [normal,head] using hit

private theorem ordinary (q : Queue) (events : List Item) (clear : events.any immediate = false) :
    collect q events = ⟨q.halted,q.pending ++ events⟩ := by
  induction events generalizing q with
  | nil => simp [collect]
  | cons e es ih =>
    simp only [List.any_cons,Bool.or_eq_false_iff] at clear
    simp [collect,clear.1,ih _ clear.2,List.append_assoc]

/-- The scheduler can return several answers in the same drained batch. Even
a recovery after the selected occurrence would halt Core synchronously, so
the whole batch must exclude recovery. Only earlier items need to be safe. -/
theorem deliveredBatch (job : Head) (cfg : Nat) (prior before after : List Item) (turns : List Turn)
    (clear : (before ++ Item.worker (appliedEvent job cfg) :: after).any immediate = false)
    (safe : Safe (prior ++ before)) (live : Live turns)
    (capacity : (prior ++ before).length < opportunities turns) :
    ∃ i, i < turns.length ∧ opportunities (turns.take i) = (prior ++ before).length ∧
      (run (collect ⟨false,prior⟩ (before ++ .worker (appliedEvent job cfg) :: after)) turns)[i]? =
        some (.notice (appliedEvent job cfg)) := by
  rw [ordinary _ _ clear,← List.append_assoc]
  exact position job cfg turns (prior ++ before) after safe live capacity

/-- The original occurrence is dispatched on the (prior.length+1)-th local
opportunity, regardless of retransmissions or equal later answers. -/
theorem deliveredAt (job : Head) (cfg : Nat) (prior : List Item) (turns : List Turn)
    (safe : Safe prior) (live : Live turns) (capacity : prior.length < opportunities turns) :
    ∃ i, i < turns.length ∧ opportunities (turns.take i) = prior.length ∧
      (run (collect ⟨false,prior⟩ [.worker (appliedEvent job cfg)]) turns)[i]? =
        some (.notice (appliedEvent job cfg)) := by
  simpa [collect,immediate,appliedEvent] using position job cfg turns prior [] safe live capacity

theorem delivered (job : Head) (cfg : Nat) (prior : List Item) (turns : List Turn)
    (safe : Safe prior) (live : Live turns) (capacity : prior.length < opportunities turns) :
    ∃ i, i < turns.length ∧
      (run (collect ⟨false,prior⟩ [.worker (appliedEvent job cfg)]) turns)[i]? =
        some (.notice (appliedEvent job cfg)) := by
  obtain ⟨i,h,_,hit⟩ := deliveredAt job cfg prior turns safe live capacity
  exact ⟨i,h,hit⟩

private def controls : Prop :=
  let notice := CommitApply.Event.blockApplied 2 41 101 7
  let q := collect ⟨false,[.other 8]⟩ [.worker notice]
  let ready : Turn := {now := 4, ingress := [9], incoming := [.other 22]}
  let due := {ready with deadlines := fun _ => some 4}
  let recover := {ready with incoming := [.worker (.recovery 2)]}
  let stop := {ready with reached := false}
  opportunities [due,ready,due,ready] = 2 ∧
  run q [due,ready,due,ready] = [.timer,.handled (.other 8),.timer,.notice notice] ∧
  run q [stop,ready,ready] = [] ∧
  run q [ready,recover] = [.handled (.other 8),.suppressed] ∧
  run q [due,due,due] = [.timer,.timer,.timer] ∧
  run ⟨false,[.worker (.diverged 2 41 53),.worker notice]⟩ [ready,ready] =
    [.handled (.worker (.diverged 2 41 53)),.suppressed]

example : controls := by unfold controls; decide +kernel

def rustRules : List (String × String) := [
  ("feedbackTake", "pub fn take_events(&mut self) -> Vec<Event> {
    std::mem::take(&mut self.events)
  }"),
  ("feedbackCollect", r#"fn collect(&mut self) {
    for event in self.exec.take_events() {
      if matches!(event, Event::PublicationRecoveryRequired { .. }) {
        self.out.retain(|op| !matches!(op, Op::Send { .. } | Op::Exec(_)));
        let actions = self.core.handle(self.now, event);
        self.route(actions);
        continue;
      }
      if let Event::BlockApplied { height, config, .. } = &event {
        if let Some(metrics) = self.metrics.as_mut() {
          metrics.applied(self.now, *height);
        }
        for exceeded in applied_frame_limits(self.frame_limit, *height, config).into_iter().flatten() {
          iroha_logger::error!(?exceeded, "sumeragi configuration outgrows the transport");
          self.out.push_back(Op::Report(Report::FrameLimit(exceeded)));
        }
      }
      self.local.push_back(event);
    }
  }"#),
  ("feedbackHandle", "pub fn handle(&mut self, now: Millis, event: Event) {
    self.now = now;
    let applied = self.exec.applied();
    let Some(event) = custody::admit(&mut self.custody, &self.core, &*self.hasher, applied, event) else {
      return;
    };
    let actions = self.core.handle(now, event);
    self.route(actions);
  }"),
  ("feedbackHalt", "fn halt(&mut self, reason: HaltReason) {
    if self.halted.is_none() {
      self.halted = Some(reason);
      self.out.push(Action::Halt(reason));
    }
  }"),
  ("feedbackServeOnly", "pub(super) fn serve_only(&mut self, event: Event) {
    if let Event::Message { from, msg } = event && msg.instance() == &self.instance {
      match msg {
        WireMessage::SyncRequest(request) => self.serve_sync(from, &request),
        WireMessage::PayloadRequest(request) => {
          self.on_block_request(from, request.height, request.block_hash);
        }
        _ => {}
      }
    }
  }"),
  ("feedbackLoop", r#"if let Some(event) = kernel.next_input(now) {
    let first_output = kernel.out.len();
    kernel.handle(now, event);
    if let Some(fault) = shared.node_gate.commit_contradiction(&kernel, first_output) {
      shared.publish(&mut kernel);
      contained("observer", || workers.observer.fault(&fault));
      contained("observer", || {
        workers.observer.halt(&HaltReason::SafetyRecordInconsistent)
      });
      return Err(Worker::Loop);
    }
    let operations = kernel.poll(clock.now());
    drop(operation);
    workers.dispatch(operations)?;
    shared.publish(&mut kernel);
    continue;
  }"#),
  ("feedbackHalted", "if self.halted.is_some() {
    self.serve_only(event);
    return std::mem::take(&mut self.out);
  }"),
  ("feedbackDiverged", "Event::ApplyDiverged { height, .. } => self.halt(HaltReason::ApplyDiverged { height }),"),
  ("feedbackRecovery", r#"Event::PublicationRecoveryRequired { height } => {
    if !cfg!(sumeragi_mutation = "MS42") {
      self.halt(HaltReason::PublicationRecoveryRequired { height });
    }
  }"#)]

end Sumeragi.DriverFeedback
