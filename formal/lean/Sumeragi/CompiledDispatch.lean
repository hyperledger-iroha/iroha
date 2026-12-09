import Sumeragi.CompiledDispatchProgram
import Sumeragi.NodeTiming

/-! Core::handle dispatch on normal returns. The MIR projection preserves
event field origins, the monotonic clock update, halt reads, handler calls
and the final take of the action queue. The semantics of external handlers
and the ownership of arguments remain inputs. -/
namespace Sumeragi.CompiledDispatch

def EventTag.arity : EventTag → Nat
  | .tick => 0
  | .message | .payloadBuilt | .payloadAuthored | .proposalAdmissionRecovered => 2
  | .controlWitnessBuilt | .executed | .applyDiverged => 3
  | .signingFailed | .blockApplied => 4
  | _ => 1

/-- The two terminal inputs use the original height even though divergence
also carries two digests. A work report is stored, not handled. Every other active event
forwards its fields. -/
def dispatch (t : EventTag) : Op :=
  match t with
  | .publicationRecoveryRequired => .reject .recovery 0
  | .applyDiverged => .reject .diverged 0
  | .work => .setWork 0
  | t => .invoke t (List.range t.arity)

/-- A running Core samples its load attestation (`sampleLoad`) before it applies any event,
so the sample reads the work report as of the previous event (§2.1). -/
theorem handle_eq (tag : EventTag) (stopped : Bool) :
    handle tag stopped = [.clock,.observe] ++
      (if stopped then [.serve] else [.sampleLoad,dispatch tag,.finish]) ++ [.take] := by
  cases stopped <;> cases tag <;> decide

theorem finish_eq (atEntry afterSync : Bool) :
    finish atEntry afterSync =
      [.observe] ++ (if atEntry then [] else [.processSync,.requestSync]) ++
      [.observe] ++ (if afterSync then [] else [.requestProposal,.driveControl]) := by
  cases atEntry <;> cases afterSync <;> rfl

/-- Handlers can change the halt state. Read the second guard from the state
returned by both sync calls. The call trace records the two reads in order. -/
def maintained {σ : Type} (stopped : σ → Bool) (call : Maintenance → σ → σ) (s : σ) :=
  let first := stopped s
  let synced := if first then s else call .requestSync (call .processSync s)
  let second := stopped synced
  let program := finish first second
  let result := program.foldl (fun state op => if op == .observe then state else call op state) s
  (program,result)

theorem maintained_eq {σ} (stopped : σ → Bool) (call : Maintenance → σ → σ) (s : σ) :
    let synced := if stopped s then s else call .requestSync (call .processSync s)
    (maintained stopped call s).2 =
      if stopped synced then synced else call .driveControl (call .requestProposal synced) := by
  cases a : stopped s with
  | true => simp [maintained,a,finish]
  | false =>
    cases b : stopped (call .requestSync (call .processSync s)) <;>
      simp [maintained,a,b,finish] <;> rfl

structure HaltState (ρ α : Type) where
  reason : Option ρ
  pending : List α

def record (wrap : ρ → α) (r : ρ) (s : HaltState ρ α) : HaltState ρ α :=
  (halt s.reason.isSome).foldl (fun prior op =>
    match op with
    | .observe => prior
    | .saveReason => {prior with reason := some r}
    | .publishHalt => {prior with pending := prior.pending ++ [wrap r]}) s

theorem firstHalt (r : ρ) (wrap : ρ → α) (pending : List α) :
    record wrap r ⟨none,pending⟩ = ⟨some r,pending ++ [wrap r]⟩ := rfl

theorem repeatHalt (first next : ρ) (wrap : ρ → α) (pending : List α) :
    record wrap next ⟨some first,pending⟩ = ⟨some first,pending⟩ := rfl

/-- An irreversible worker report records its own height exactly once.
The post-handler guard suppresses sync, proposal and control work on that
return. All subsequent events enter the halted serving path. -/
theorem terminalReturn (fault : Failure) (height : UInt64) (pending : List α)
    (wrap : Failure × UInt64 → α) (later : EventTag) :
    let tag : EventTag := match fault with
      | .diverged => .applyDiverged
      | .recovery => .publicationRecoveryRequired
    let stopped := record wrap (fault,height) ⟨none,pending⟩
    handle tag false = [.clock,.observe,.sampleLoad,.reject fault 0,.finish,.take] ∧
    stopped.reason = some (fault,height) ∧ stopped.pending = pending ++ [wrap (fault,height)] ∧
    finish stopped.reason.isSome stopped.reason.isSome = [.observe,.observe] ∧
    handle later stopped.reason.isSome = [.clock,.observe,.serve,.take] := by
  cases fault <;> simp [handle_eq,dispatch,firstHalt,finish]

/-- Interpret the handler arguments in the original scheduler event. Field
handles designate complete values at the Rust/Lean interface. -/
def appliedCall (ops : List Op) (e : CommitApply.Event) : Option CommitApply.Event := do
  let .blockApplied height hash header config := e | none
  let [.clock,.observe,.sampleLoad,.invoke .blockApplied args,.finish,.take] := ops | none
  let fields := [height.toNat,hash,header,config]
  let [h,b,hdr,cfg] ← args.mapM (fun i => fields[i]?) | none
  return .blockApplied (UInt64.ofNat h) b hdr cfg

theorem appliedCall_eq (height : UInt64) (hash header cfg : Nat) :
    appliedCall (handle .blockApplied false) (.blockApplied height hash header cfg) =
      some (.blockApplied height hash header cfg) := by simp [appliedCall,handle]

theorem haltedCall (e : CommitApply.Event) :
    appliedCall (handle .blockApplied true) e = none := by cases e <;> rfl

/-- Locate the input queue and turn at the selected occurrence, including
incoming completions collected on that turn and early loop exits. -/
def turnAt (q : DriverFeedback.Queue) : List DriverFeedback.Turn → Nat →
    Option (DriverFeedback.Queue × DriverFeedback.Turn)
  | [], _ => none
  | t :: rest, i =>
    if t.reached then
      let ready := DriverFeedback.collect q t.incoming
      match i with
      | 0 => some (ready,t)
      | j+1 => turnAt (DriverFeedback.select ready t).2 rest j
    else none

theorem turnAt_eq (q : DriverFeedback.Queue) (turns : List DriverFeedback.Turn) (i : Nat) :
    ((turnAt q turns i).map fun (ready,t) => (DriverFeedback.select ready t).1) =
      (DriverFeedback.run q turns)[i]? := by
  induction turns generalizing q i with
  | nil => simp [DriverFeedback.run,turnAt]
  | cons t rest ih =>
    cases reached : t.reached <;> cases i <;>
      simp [DriverFeedback.run,turnAt,reached,ih]

/-- The live flag used by the compiled dispatcher follows from the actual
queue selected on this turn. -/
theorem selectedCall {q ts i h b hdr cfg}
    (hit : (DriverFeedback.run q ts)[i]? = some (.notice (.blockApplied h b hdr cfg))) :
    ∃ ready t, turnAt q ts i = some (ready,t) ∧ ready.halted = false ∧
      appliedCall (handle .blockApplied ready.halted) (.blockApplied h b hdr cfg) =
        some (.blockApplied h b hdr cfg) := by
  rw [← turnAt_eq] at hit
  cases atTurn : turnAt q ts i with
  | none => simp [atTurn] at hit
  | some pair =>
    obtain ⟨ready,t⟩ := pair
    have pick : (DriverFeedback.select ready t).1 = .notice (.blockApplied h b hdr cfg) := by
      simpa [atTurn] using hit
    have live := (DriverFeedback.selectedOrigin pick).1
    exact ⟨ready,t,rfl,live,live.symm ▸ appliedCall_eq h b hdr cfg⟩

open NodeApplication NodeTiming CertifiedApply

/-- The exact timed FIFO occurrence feeds its original height, hash, header
and configuration to the compiled Core handler. The callback then consumes
that same restored notice using the actual configuration decoder. -/
theorem timedDispatch {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
    {f : VoteOrigin.Formation h d} {s : Site f} {a : Available s}
    {p : AtSite s} {x : NativeApply.Session} {w : Work a x} {v : Projection a x.config p.live}
    {ts byTime} (done : AppliedWithin w v ts byTime) :
    ∃ run : Service a p x, run.toWork = w ∧ Completed run v ∧
      run.turns = DriverFairness.first ts ((w.localQueue.length+1)*13) ∧ ∃ cursor i,
      i < (w.localQueue.length+1)*13 ∧ (ts i).now.val ≤ byTime ∧
      DriverFeedback.opportunities (run.turns.take i) = w.localQueue.length ∧
      ∃ ready t, turnAt (DriverFeedback.collect ⟨false,run.localQueue⟩
        ((completion run cursor).event.toList.map DriverFeedback.Item.worker)) run.turns i = some (ready,t) ∧
        ready.halted = false ∧
        ((selected run cursor i).bind fun
          | .notice e => (appliedCall (handle .blockApplied ready.halted) e).bind (notice v.decode)
          | _ => none) = some (event a p v) := by
  obtain ⟨run,same,completed,turns,cursor,i,bound,time,position,pick,_,read⟩ := done
  obtain ⟨ready,t,atTurn,live,called⟩ := selectedCall pick
  refine ⟨run,same,completed,turns,cursor,i,bound,time,position,ready,t,atTurn,live,?_⟩
  rw [pick] at read ⊢
  simpa only [Option.bind_some,CommitApply.appliedEvent,called] using read

end Sumeragi.CompiledDispatch
