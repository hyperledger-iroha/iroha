import Sumeragi.DelayedApply
import Sumeragi.AvailabilityLiveness

/-! Lifetime of the driver’s pending BodyAvailable events and serving commands. Sources use
the native driver projection, whose configuration identity denotes the complete authority.
The local check is the same want, height, instance, configuration and original-pool check
used by Core on delivery. Regular scheduler admission and resource limits are independent. -/

namespace Sumeragi.Availability.CompletionQueue

inductive Request where
  | acquire (source : KuraAppend.Source) (carrier : Nat)
  | other (identity : Nat)
  deriving DecidableEq

inductive Event where
  | available (block : KuraAppend.Body)
  | other (identity : Nat)
  deriving DecidableEq

structure Queues where
  work : List Request
  localEvents : List Event

def Request.source? : Request → Option KuraAppend.Source
  | .acquire source _ => some source
  | .other _ => none

def Event.source? : Event → Option KuraAppend.Source
  | .available b => some b.source
  | .other _ => none

/-- The scheduler retires existing acquisitions even if Core's want changes before it
selects the event. All other commands stay in their original FIFO order. -/
def complete (q : Queues) (e : Event) : Queues :=
  ⟨match e.source? with
    | some src => q.work.filter (fun r => r.source? != some src)
    | none => q.work, q.localEvents ++ [e]⟩

def matchesWanted (a : DelayedApply.Authority) (w : DelayedApply.Wants)
    (src : KuraAppend.Source) : Event → Bool
  | .available b => b.source == src && DelayedApply.accepts a w b
  | .other _ => false

/-- A fresh action goes to ordinary scheduler admission unless this exact source has
custody which Core can accept now. The final bit records ordinary scheduler insertion. -/
def offer (a : DelayedApply.Authority) (w : DelayedApply.Wants) (q : Queues)
    (r : Request) (wouldInsert : Bool) : Queues :=
  let held := r.source?.any fun src => q.localEvents.any (matchesWanted a w src)
  if held then q else if wouldInsert then {q with work := q.work ++ [r]} else q

def takeLocal (q : Queues) := {q with localEvents := q.localEvents.tail}

theorem completion_preserves_exact_work (q : Queues) (b : KuraAppend.Body) (r : Request) :
    r ∈ (complete q (.available b)).work ↔ r ∈ q.work ∧ r.source? ≠ some b.source := by
  simp [complete, Event.source?]

/-- Multiple worker events in one completion retire exactly the associated full sources;
earlier, unrelated queued commands survive every event. -/
theorem batch_retirement (events : List Event) (q : Queues) (r : Request) :
    r ∈ (events.foldl complete q).work ↔ r ∈ q.work ∧
      ∀ e ∈ events, ∀ src, e.source? = some src → r.source? ≠ some src := by
  induction events generalizing q with
  | nil => simp
  | cons e es ih =>
    rw [List.foldl_cons, ih, List.forall_mem_cons]
    cases e with
    | available b => simp [completion_preserves_exact_work, Event.source?, and_assoc]
    | other i => simp [complete, Event.source?]

theorem matching_offer_suppressed (a w q b carrier ordinarily)
    (pending : Event.available b ∈ q.localEvents) (valid : DelayedApply.accepts a w b = true) :
    offer a w q (.acquire b.source carrier) ordinarily = q := by
  have held : q.localEvents.any (matchesWanted a w b.source) = true :=
    List.any_eq_true.mpr ⟨_, pending, by simp [matchesWanted, valid]⟩
  simp [offer, Request.source?, held]

theorem retry_eligible_iff (a w q src carrier) :
    (offer a w q (.acquire src carrier) true).work = q.work ++ [.acquire src carrier] ↔
    ∀ b, Event.available b ∈ q.localEvents → b.source = src → DelayedApply.accepts a w b = false := by
  have next : q.work ≠ q.work ++ [Request.acquire src carrier] := by
    intro eq
    have := congrArg List.length eq
    simp at this
  simp only [offer, Request.source?, Option.any_some]
  cases held : q.localEvents.any (matchesWanted a w src) with
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte, true_iff]
    intro b mem eq
    have bad := List.any_eq_false.mp held (.available b) mem
    simpa [matchesWanted, eq] using bad
  | true =>
    obtain ⟨e, mem, yes⟩ := List.any_eq_true.mp held
    cases e with
    | other i => simp [matchesWanted] at yes
    | available b =>
      simp only [matchesWanted, Bool.and_eq_true, beq_iff_eq] at yes
      simp [next]
      exact ⟨b, mem, yes.1, yes.2⟩

/-- Once Core pops the last acceptable matching completion the driver can forward a fresh
request, including after a discarded completion. No change to the original wanted source
or carrier is required. -/
theorem retry_after_last_completion (a w work rest) (b : KuraAppend.Body) (carrier)
    (clear : ∀ other, Event.available other ∈ rest → other.source = b.source →
      DelayedApply.accepts a w other = false) :
    (offer a w (takeLocal ⟨work, .available b :: rest⟩) (.acquire b.source carrier) true).work =
      work ++ [.acquire b.source carrier] :=
  (retry_eligible_iff ..).2 clear

/-- Interleaved driver turns between a completion and its consumption. A worker owns at
most one turn. At each new offer a local body for this source is still currently wanted.
Other local events can be consumed, ordinary queue admission can refuse, and independent
worker work can finish. The trace records dispatches from the payload-command queue. -/
inductive BeforeConsumption (src : KuraAppend.Source) : Bool → Queues → List Request → Queues → Prop
  | stop (busy q) : BeforeConsumption src busy q [] q
  | offerWork {busy q sent dst} (a w r ordinarily) (b : KuraAppend.Body) (source : b.source = src)
      (pending : Event.available b ∈ q.localEvents) (valid : DelayedApply.accepts a w b = true)
      (later : BeforeConsumption src busy (offer a w q r ordinarily) sent dst) :
      BeforeConsumption src busy q sent dst
  | dispatch {q sent dst} (r rest) (head : q.work = r :: rest)
      (later : BeforeConsumption src true {q with work := rest} sent dst) :
      BeforeConsumption src false q (r :: sent) dst
  | priorityWork {q sent dst} (later : BeforeConsumption src true q sent dst) :
      BeforeConsumption src false q sent dst
  | workerDone {q sent dst} (events : List Event)
      (later : BeforeConsumption src false (events.foldl complete q) sent dst) :
      BeforeConsumption src true q sent dst
  | otherLocalInput {busy q sent dst} (pending : ∃ b, Event.available b ∈ (takeLocal q).localEvents ∧ b.source = src)
      (later : BeforeConsumption src busy (takeLocal q) sent dst) :
      BeforeConsumption src busy q sent dst

private def Absent (src : KuraAppend.Source) (commands : List Request) :=
  ∀ r ∈ commands, r.source? ≠ some src

private theorem offered_member {a w q r ordinarily x} (mem : x ∈ (offer a w q r ordinarily).work) :
    x ∈ q.work ∨ x = r := by
  cases held : r.source?.any (fun src => q.localEvents.any (matchesWanted a w src)) <;>
    cases ordinarily <;> simp [offer, held] at mem <;> first | exact Or.inl mem | exact mem

private theorem interval_preserves_absence {src busy q sent dst}
    (path : BeforeConsumption src busy q sent dst) (absent : Absent src q.work) :
    Absent src sent ∧ Absent src dst.work := by
  induction path with
  | stop => exact ⟨by simp [Absent], absent⟩
  | @offerWork busy q sent dst a w r ordinarily b source pending valid later ih =>
    apply ih
    cases r with
    | acquire key carrier =>
      by_cases eq : key = b.source
      · subst key
        rw [matching_offer_suppressed a w q b carrier ordinarily pending valid]
        exact absent
      · intro item mem
        rcases offered_member mem with old | rfl
        · exact absent item old
        · simpa [Request.source?, ← source] using eq
    | other identity =>
      intro item mem
      rcases offered_member mem with old | rfl
      · exact absent item old
      · simp [Request.source?]
  | dispatch r rest head later ih =>
    have clear := ih (fun req mem => absent req (head ▸ List.mem_cons_of_mem r mem))
    exact ⟨by simpa [Absent, absent r (head ▸ List.mem_cons_self), clear.1] using clear.1, clear.2⟩
  | priorityWork later ih => exact ih absent
  | workerDone events later ih =>
    apply ih
    intro r held
    exact absent r ((batch_retirement events _ r).mp held).1
  | otherLocalInput pending later ih => exact ih absent

/-- After worker completion there is no second acquisition of the same full authority
in any finite prefix of the interval: none dispatched and none waiting in the queue. -/
theorem no_second_acquisition (q : Queues) (b : KuraAppend.Body) {sent dst}
    (path : BeforeConsumption b.source false (complete q (.available b)) sent dst) :
    (∀ carrier, Request.acquire b.source carrier ∉ sent) ∧
    (∀ carrier, Request.acquire b.source carrier ∉ dst.work) := by
  have clear := interval_preserves_absence path
    (fun r mem => ((completion_preserves_exact_work q b r).mp mem).2)
  exact ⟨fun carrier member => clear.1 (.acquire _ carrier) member rfl,
    fun carrier member => clear.2 (.acquire _ carrier) member rfl⟩

/-- The availability model uses natural heights and projects the omitted fields of
the native configuration by its complete identity. Its layout and payload limit are
read from that same independently authenticated configuration. -/
def availabilitySource (s : KuraAppend.Source) (layout maxBytes : KuraAppend.Config → Nat) :
    Source where
  instanceId := s.instanceId
  height := s.height.toNat
  blockHash := s.blockHash
  epoch := s.config.epoch
  containsHeight h := decide (s.config.first.toNat ≤ h ∧ h ≤ s.config.last.toNat ∧
    s.config.first < s.config.last)
  committee := s.config.members
  layout := layout s.config
  maxBlockBytes := maxBytes s.config
  configRemainder := s.config.id

/-- A signed network reconstruction and a subsequent driver offer use the same native
source and payload. Core acceptance includes the body's original funding owners. -/
theorem issued_then_suppressed {p f h g schedule t} (a w q) (b : KuraAppend.Body)
    (layout maxBytes carrier)
    (prepared : Verified p (availabilitySource b.source layout maxBytes) f h g)
    (issued : Progress.Issued p (availabilitySource b.source layout maxBytes) f h g
      schedule t b.payload) (valid : DelayedApply.accepts a w b = true) :
    Delivered p (availabilitySource b.source layout maxBytes) f h g
      (Progress.run p (availabilitySource b.source layout maxBytes) f h g schedule (t+1)).slots b.payload ∧
    Request.acquire b.source carrier ∉ (complete q (.available b)).work ∧
    offer a w (complete q (.available b)) (.acquire b.source carrier) true =
      complete q (.available b) := by
  refine ⟨Progress.issuedIntegrity prepared issued, ?_, ?_⟩
  · intro held
    exact ((completion_preserves_exact_work q b _).mp held).2 rfl
  · apply matching_offer_suppressed _ _ _ _ _ _ _ valid
    simp [complete]

def rustRules : List (String × String) := [
  ("acquisitionDispatch", r#"if self.in_flight {
            return None;
        }
        let work = self
            .applied
            .take()
            .map(PayloadWork::Applied)
            .or_else(|| {
                self.retain
                    .take()
                    .map(|(height, keep)| PayloadWork::Retain { height, keep })
            })
            .or_else(|| self.author.take())
            .or_else(|| self.work.pop_front());
        if let Some(work) = work {
            self.in_flight = true;
            return Some(ServeRequest::Payload(Box::new(work)));
        }"#),
  ("servedToLocal", r#"self.local.extend(self.serve.done(now, served));"#),
  ("completedAcquisitions", r#"self.in_flight = false;
        self.in_flight_refusal = None;
        #[cfg(not(all(test, sumeragi_core_mutation = "HC987")))]
        for event in &served.events {
            if let Event::BodyAvailable { block } = event {
                self.work.retain(|work| {
                    !matches!(work, PayloadWork::Acquire { source, .. }
                    if source == block.source())
                });
            }
        }"#),
  ("pendingAcquisition", r#"#[cfg(not(all(test, sumeragi_core_mutation = "HC988")))]
        if let Action::AcquirePayload { source, .. } = &action
            && self.local.iter().any(|event| {
                matches!(event, Event::BodyAvailable { block }
                if block.source() == source && self.core.wanted_body_hash(block).is_some())
            })
        {
            return;
        }"#)]

end Sumeragi.Availability.CompletionQueue
